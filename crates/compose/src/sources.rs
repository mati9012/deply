use std::path::Path;

use serde_json::Value;

use crate::{
    Build, Mount, MountSource, Service, Variables, Volume,
    reader::{Reader, shown},
};

const IMAGE_REJECTED: &str = "is not a valid image name.";
const OUTSIDE_REPOSITORY: &str = "must be a path inside the repository.";

pub fn read_image(reader: &mut Reader<'_>, place: &str, value: &Value) -> Option<String> {
    let text = reader.text(place, value)?;
    let place_image = image_reference(&text);
    if place_image.is_none() {
        reader.reject(place, IMAGE_REJECTED);
    }
    place_image
}

fn image_reference(text: &str) -> Option<String> {
    let (name, digest) = match text.split_once('@') {
        Some((name, digest)) => (name, Some(digest)),
        None => (text, None),
    };
    let last = name.rfind('/').map_or(0, |slash| slash + 1);
    let (repository, tag) = match name[last..].split_once(':') {
        Some((image, tag)) => (&name[..last + image.len()], Some(tag)),
        None => (name, None),
    };
    let is_component = |component: &str| {
        component.starts_with(|first: char| first.is_ascii_alphanumeric())
            && component.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
            })
    };
    let is_tag = |tag: &str| {
        (1..=128).contains(&tag.len())
            && tag
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    let is_digest = |digest: &str| {
        digest.strip_prefix("sha256:").is_some_and(|hash| {
            hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    };
    let is_registry = |name: &str| {
        (name.contains(['.', ':']) || name == "localhost")
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte))
    };
    let path = match repository.split_once('/') {
        Some((registry, path)) if is_registry(registry) => path,
        _ => repository,
    };
    let is_allowed = repository.len() <= 255
        && path.split('/').all(is_component)
        && tag.is_none_or(is_tag)
        && digest.is_none_or(is_digest);
    if !is_allowed {
        return None;
    }
    Some(match (tag, digest) {
        (None, None) => format!("{repository}:latest"),
        _ => text.to_owned(),
    })
}

pub fn read_build(reader: &mut Reader<'_>, build_place: &str, value: &Value) -> Option<Build> {
    let mut context = Some(String::new());
    let mut dockerfile = Some("Dockerfile".to_owned());
    let mut target = None;
    let mut arguments = Variables::new();
    if let Value::Object(settings) = value {
        for (key, value) in settings {
            let place = format!("{build_place}.{}", shown(key));
            match key.as_str() {
                "context" => context = read_context(reader, &place, value),
                "dockerfile" => dockerfile = read_path(reader, &place, value),
                "target" => target = reader.checked_text(&place, value, is_name),
                "args" => arguments = reader.variables(&place, value),
                "dockerfile_inline" => reader.reject(
                    &place,
                    "is not supported. Save the Dockerfile in the repository.",
                ),
                _ => reader.ignore_key(build_place, key, value),
            }
        }
    } else {
        context = read_context(reader, build_place, value);
    }
    let dockerfile = dockerfile?;
    if dockerfile.is_empty() {
        reader.reject(build_place, OUTSIDE_REPOSITORY);
        return None;
    }
    Some(Build {
        context: context?,
        dockerfile,
        target,
        arguments,
    })
}

fn read_context(reader: &mut Reader<'_>, place: &str, value: &Value) -> Option<String> {
    let text = reader.text(place, value)?;
    if is_remote(&text) {
        return Some(text);
    }
    read_path(reader, place, value)
}

pub fn is_remote(context: &str) -> bool {
    ["https://", "http://", "git://", "ssh://", "git@"]
        .iter()
        .any(|scheme| context.starts_with(scheme))
}

fn read_path(reader: &mut Reader<'_>, place: &str, value: &Value) -> Option<String> {
    let text = reader.text(place, value)?;
    let path = path_inside("", &text);
    if path.is_none() {
        reader.reject(place, OUTSIDE_REPOSITORY);
    }
    path
}

pub fn path_inside(directory: &str, path: &str) -> Option<String> {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-/@+ ".contains(&byte);
    if path.is_empty() || path.starts_with('/') || path.len() > 200 || !path.bytes().all(is_plain) {
        return None;
    }
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

pub fn read_mounts(reader: &mut Reader<'_>, service: &mut Service, place: &str, value: &Value) {
    let Some(items) = value.as_array() else {
        reader.reject(place, "must be a list.");
        return;
    };
    for (position, item) in items.iter().enumerate() {
        let place = format!("{place}[{position}]");
        let mount = match item {
            Value::Object(_) => read_long_mount(reader, service, &place, item),
            _ => read_short_mount(reader, &service.name, &place, item),
        };
        if let Some(mount) = mount {
            service.mounts.retain(|other| other.path != mount.path);
            service.mounts.push(mount);
        }
    }
}

fn read_short_mount(
    reader: &mut Reader<'_>,
    service: &str,
    place: &str,
    value: &Value,
) -> Option<Mount> {
    let text = reader.text(place, value)?;
    let mut parts = text.splitn(3, ':');
    let source = parts.next().unwrap_or_default();
    let Some(target) = parts.next() else {
        return mount(reader, service, place, ("", source), false);
    };
    let options = parts.next().unwrap_or_default();
    let is_read_only = options.split(',').any(|option| option == "ro");
    mount(reader, service, place, (source, target), is_read_only)
}

fn read_long_mount(
    reader: &mut Reader<'_>,
    service: &mut Service,
    place: &str,
    value: &Value,
) -> Option<Mount> {
    let settings = reader.object(place, value)?;
    let mut kind = String::new();
    let (mut source, mut target) = (String::new(), String::new());
    let mut is_read_only = false;
    for (key, value) in settings {
        match key.as_str() {
            "type" => kind = reader.text(place, value)?,
            "source" | "src" => source = reader.text(place, value)?,
            "target" | "dst" | "destination" => target = reader.text(place, value)?,
            "read_only" => is_read_only = reader.is_true(place, value),
            "bind" | "volume" | "tmpfs" | "consistency" => {}
            _ => reader.ignore_key(place, key, value),
        }
    }
    match kind.as_str() {
        "volume" | "bind" => mount(
            reader,
            &service.name,
            place,
            (&source, &target),
            is_read_only,
        ),
        "tmpfs" => {
            service
                .options
                .temporary_directories
                .insert(target, String::new());
            None
        }
        _ => {
            reader.reject(place, "has an unknown type. Use volume, bind or tmpfs.");
            None
        }
    }
}

fn mount(
    reader: &mut Reader<'_>,
    service: &str,
    place: &str,
    (source, target): (&str, &str),
    is_read_only: bool,
) -> Option<Mount> {
    if !is_container_path(target) {
        reader.reject(
            place,
            "must be mounted at a full path inside the container.",
        );
        return None;
    }
    let is_socket = Path::new(source)
        .extension()
        .is_some_and(|extension| extension == "sock");
    let (source, holds_data) = if source.is_empty() {
        let name = format!(
            "{service}{}",
            target.replace(|next| !is_name_byte(next), "-")
        );
        (named(&name), true)
    } else if source.starts_with(['/', '~']) {
        (
            MountSource::Server(source.to_owned()),
            !is_read_only && !is_socket,
        )
    } else if source.starts_with('.') {
        let Some(path) = path_inside("", source) else {
            reader.reject(place, OUTSIDE_REPOSITORY);
            return None;
        };
        (MountSource::Repository(path), !is_read_only)
    } else if is_name(source) {
        (named(source), true)
    } else {
        reader.reject(place, "has a volume name that is not allowed.");
        return None;
    };
    Some(Mount {
        source,
        path: target.to_owned(),
        is_read_only,
        holds_data,
        is_required: false,
    })
}

fn named(name: &str) -> MountSource {
    MountSource::Volume(Volume {
        name: name.to_owned(),
        ..Default::default()
    })
}

fn is_name_byte(next: char) -> bool {
    next.is_ascii_alphanumeric() || "._-".contains(next)
}

pub fn is_container_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 200
        && !path.contains([':', '\0', '\n'])
        && !path.split('/').any(|part| part == "..")
        && path.split('/').any(|part| !part.is_empty())
}

pub fn is_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.starts_with(|first: char| first.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::{image_reference, path_inside};

    #[test]
    fn adds_the_default_tag() {
        for (text, expected) in [
            ("redis", "redis:latest"),
            ("postgres:17-alpine", "postgres:17-alpine"),
            ("ghcr.io/me/app", "ghcr.io/me/app:latest"),
            ("localhost:5000/app", "localhost:5000/app:latest"),
            (
                "registry.home:5000/me/app:v1",
                "registry.home:5000/me/app:v1",
            ),
        ] {
            assert_eq!(image_reference(text).as_deref(), Some(expected));
        }
        let pinned = format!("docker.io/library/redis:7@sha256:{}", "a".repeat(64));
        assert_eq!(image_reference(&pinned), Some(pinned));
    }

    #[test]
    fn refuses_broken_names() {
        for text in [
            "",
            "https://ghcr.io/app",
            "app@sha256:short",
            "app:tag:tag",
            "a//b",
            "app:ta/g x",
            "../app",
        ] {
            assert_eq!(image_reference(text), None, "{text}");
        }
    }

    #[test]
    fn keeps_paths_inside_the_repository() {
        assert_eq!(path_inside("", "."), Some(String::new()));
        assert_eq!(path_inside("deploy", "../api/"), Some("api".to_owned()));
        assert_eq!(
            path_inside("deploy", "./web"),
            Some("deploy/web".to_owned())
        );
        for path in [
            "",
            "/etc",
            "..",
            "a/../../b",
            "https://evil.example/x",
            "a#b",
            "a:b",
            "a\nb",
        ] {
            assert_eq!(path_inside("", path), None, "{path}");
        }
    }
}

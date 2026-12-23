use serde_json::Value;

use crate::{
    Build, Mount, Variables,
    reader::{Reader, shown},
};

const REGISTRIES: [&str; 12] = [
    "docker.io",
    "ghcr.io",
    "quay.io",
    "gcr.io",
    "public.ecr.aws",
    "mcr.microsoft.com",
    "registry.gitlab.com",
    "registry.k8s.io",
    "docker.elastic.co",
    "docker.n8n.io",
    "lscr.io",
    "codeberg.org",
];
const REGISTRY_REJECTED: &str =
    "the image must come from a public registry such as docker.io, ghcr.io or quay.io.";
const HOST_DIRECTORY: &str = "mounts a file or directory of the server. Use a named volume or copy the file in a Dockerfile.";
const UNNAMED_VOLUME: &str = "is a volume without a name. Give it a name and add it to volumes.";
const OUTSIDE_REPOSITORY: &str = "must be a path inside the repository.";

pub fn read_image(reader: &mut Reader<'_>, place: &str, value: &Value) -> Option<String> {
    let text = reader.text(place, value)?;
    let place_image = image_reference(&text);
    if place_image.is_none() {
        reader.reject(place, REGISTRY_REJECTED);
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
        !component.is_empty()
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
    let first = repository.split('/').next()?;
    let names_registry = repository.contains('/') && (first.contains('.') || first == "localhost");
    let is_allowed = repository.len() <= 200
        && repository.split('/').all(is_component)
        && (!names_registry || REGISTRIES.contains(&first))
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

pub fn read_build(
    reader: &mut Reader<'_>,
    place: &str,
    value: &Value,
    directory: &str,
) -> Option<Build> {
    let mut context = Some(directory.to_owned());
    let mut dockerfile = Some("Dockerfile".to_owned());
    let mut target = None;
    let mut arguments = Variables::new();
    if let Value::Object(settings) = value {
        for (key, value) in settings {
            let place = format!("{place}.{}", shown(key));
            match key.as_str() {
                "context" => context = read_path(reader, &place, value, directory),
                "dockerfile" => dockerfile = read_path(reader, &place, value, ""),
                "target" => target = reader.checked_text(&place, value, is_name),
                "args" => arguments = reader.variables(&place, value),
                "cache_from" | "cache_to" | "labels" | "pull" => {
                    reader.note(&place, "has no effect in Deply.");
                }
                _ => reader.reject_key(&place, key, value),
            }
        }
    } else {
        context = read_path(reader, place, value, directory);
    }
    let dockerfile = dockerfile?;
    if dockerfile.is_empty() {
        reader.reject(place, OUTSIDE_REPOSITORY);
        return None;
    }
    Some(Build {
        context: context?,
        dockerfile,
        target,
        arguments,
    })
}

fn read_path(
    reader: &mut Reader<'_>,
    place: &str,
    value: &Value,
    directory: &str,
) -> Option<String> {
    let text = reader.text(place, value)?;
    let path = path_inside(directory, &text);
    if path.is_none() {
        reader.reject(place, OUTSIDE_REPOSITORY);
    }
    path
}

fn path_inside(directory: &str, path: &str) -> Option<String> {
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

pub fn read_mounts(reader: &mut Reader<'_>, place: &str, value: &Value) -> Vec<Mount> {
    let Some(items) = value.as_array() else {
        reader.reject(place, "must be a list.");
        return Vec::new();
    };
    let mut mounts = Vec::new();
    for (position, item) in items.iter().enumerate() {
        let place = format!("{place}[{position}]");
        let mount = match item {
            Value::Object(_) => read_long_mount(reader, &place, item),
            _ => read_short_mount(reader, &place, item),
        };
        mounts.extend(mount);
    }
    mounts
}

fn read_short_mount(reader: &mut Reader<'_>, place: &str, value: &Value) -> Option<Mount> {
    let text = reader.text(place, value)?;
    let mut parts = text.splitn(3, ':');
    let source = parts.next().unwrap_or_default();
    let Some(target) = parts.next() else {
        reader.reject(place, UNNAMED_VOLUME);
        return None;
    };
    let mut is_read_only = false;
    for option in parts.next().unwrap_or_default().split(',') {
        match option {
            "ro" => is_read_only = true,
            "" | "rw" | "z" | "Z" => {}
            _ => {
                reader.reject(place, "has an option that is not supported.");
                return None;
            }
        }
    }
    named_mount(reader, place, source, target, is_read_only)
}

fn read_long_mount(reader: &mut Reader<'_>, place: &str, value: &Value) -> Option<Mount> {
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
            _ => reader.reject_key(place, key, value),
        }
    }
    match kind.as_str() {
        "volume" => named_mount(reader, place, &source, &target, is_read_only),
        "bind" => {
            reader.reject(place, HOST_DIRECTORY);
            None
        }
        _ => {
            reader.reject(place, "has a type that is not supported. Use volume.");
            None
        }
    }
}

fn named_mount(
    reader: &mut Reader<'_>,
    place: &str,
    source: &str,
    target: &str,
    is_read_only: bool,
) -> Option<Mount> {
    let reason = if source.is_empty() {
        UNNAMED_VOLUME
    } else if source.starts_with(['.', '~']) || source.contains(['/', '\\']) {
        HOST_DIRECTORY
    } else if !is_name(source) {
        "has a volume name that is not allowed."
    } else if !is_container_path(target) {
        "must be mounted at a full path inside the container."
    } else {
        return Some(Mount {
            volume: source.to_owned(),
            path: target.to_owned(),
            is_read_only,
        });
    };
    reader.reject(place, reason);
    None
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
        ] {
            assert_eq!(image_reference(text).as_deref(), Some(expected));
        }
        let pinned = format!("docker.io/library/redis:7@sha256:{}", "a".repeat(64));
        assert_eq!(image_reference(&pinned), Some(pinned));
    }

    #[test]
    fn refuses_registries_inside_the_network() {
        for text in [
            "",
            "localhost/app",
            "localhost:5000/app",
            "169.254.169.254/latest",
            "10.0.0.1:5000/app",
            "INTERNAL/app",
            "registry.internal/app",
            "ghcr.io:8080/app",
            "ghcr.io.evil.example/app",
            "[::1]/app",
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

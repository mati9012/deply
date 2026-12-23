use serde_json::{Map, Value};

use crate::{
    Condition, Dependency, FileContent, HealthCheck, ImageSource, Mount, MountSource, Service,
    Variables,
    options::read_option,
    reader::{FoundFile, Reader, is_blank, scalar, shown},
    sources::{is_container_path, is_name, path_inside, read_build, read_image, read_mounts},
};

pub type Definitions = Map<String, Value>;

const DEFAULT_FILE_MODE: u32 = 0o444;
const LIMITS: &str = "has no effect. The limits come from the settings of the application.";

pub fn read_service(
    reader: &mut Reader<'_>,
    name: &str,
    value: &Value,
    definitions: &Definitions,
) -> Service {
    let mut service = Service {
        name: name.to_owned(),
        aliases: vec![name.to_owned()],
        ..Default::default()
    };
    let Some(settings) = value.as_object() else {
        reader.reject(name, "must be a list of settings.");
        return service;
    };
    if let Some(value) = settings.get("env_file") {
        read_env_file(reader, &mut service, value);
    }
    match (settings.get("build"), settings.get("image")) {
        (Some(build), _) => {
            service.built_image = settings
                .get("image")
                .and_then(|image| read_image(reader, &format!("{name}.image"), image));
            if let Some(build) = read_build(reader, &format!("{name}.build"), build) {
                service.image = ImageSource::Build(build);
            }
        }
        (None, Some(image)) => {
            if let Some(image) = read_image(reader, &format!("{name}.image"), image) {
                service.image = ImageSource::Pull(image);
            }
        }
        (None, None) => reader.reject(name, "needs image or build."),
    }
    for (key, value) in settings {
        read_setting(reader, &mut service, key, value);
    }
    for (kind, directory) in [("configs", "/"), ("secrets", "/run/secrets/")] {
        if let Some(value) = settings.get(kind) {
            read_shared_files(reader, &mut service, (kind, directory), value, definitions);
        }
    }
    service
}

fn read_setting(reader: &mut Reader<'_>, service: &mut Service, key: &str, value: &Value) {
    let place = format!("{}.{}", service.name, shown(key));
    match key {
        "image" | "build" | "env_file" | "profiles" | "configs" | "secrets" | "expose" => {}
        "command" => service.command = reader.words(&place, value),
        "entrypoint" => service.entrypoint = reader.words(&place, value),
        "environment" => {
            let environment = reader.variables(&place, value);
            service.environment.extend(environment);
        }
        "hostname" => service.hostname = reader.checked_text(&place, value, is_name),
        "user" => service.user = reader.checked_text(&place, value, is_user),
        "working_dir" => {
            service.working_directory = reader.checked_text(&place, value, is_container_path);
        }
        "container_name" => {
            let alias = reader.checked_text(&place, value, is_name);
            service.aliases.extend(alias);
        }
        "volumes" => read_mounts(reader, service, &place, value),
        "depends_on" => service.dependencies = read_dependencies(reader, &place, value),
        "healthcheck" => service.health_check = read_health_check(reader, &place, value),
        "networks" => read_networks(reader, service, &place, value),
        "ports" => {
            let ports = value.as_array().into_iter().flatten();
            service.ports = ports.filter_map(container_port).collect();
        }
        "links" => {
            for link in reader.texts(&place, value) {
                let (target, alias) = link.split_once(':').unwrap_or((&link, &link));
                service.links.push((target.to_owned(), alias.to_owned()));
            }
        }
        "volumes_from" => {
            service.shared_mounts = reader
                .texts(&place, value)
                .iter()
                .map(|entry| entry.split(':').next().unwrap_or_default().to_owned())
                .collect();
        }
        "restart" => {
            if let Some(policy) = reader.text(&place, value)
                && !["no", "false", "always", "unless-stopped"].contains(&policy.as_str())
                && !policy.starts_with("on-failure")
            {
                reader.reject(&place, "has a value that is not allowed.");
            }
        }
        "deploy" => read_deploy(reader, &place, value),
        "mem_limit" | "memswap_limit" | "mem_reservation" | "cpus" | "cpu_shares"
        | "pids_limit" => reader.note(&place, LIMITS),
        _ if read_option(reader, &mut service.options, &place, key, value) => {}
        _ => reader.ignore_key(&service.name, key, value),
    }
}

fn container_port(value: &Value) -> Option<u16> {
    let target = value.get("target").unwrap_or(value);
    let text = scalar(target)?;
    let text = text.split('/').next()?;
    text.rsplit(':').next()?.split('-').next()?.parse().ok()
}

fn read_env_file(reader: &mut Reader<'_>, service: &mut Service, value: &Value) {
    let place = format!("{}.env_file", service.name);
    let entries = match value {
        Value::Array(entries) => entries.as_slice(),
        Value::Null => return,
        entry => std::slice::from_ref(entry),
    };
    for entry in entries {
        let Some(path) = reader.text(&place, entry.get("path").unwrap_or(entry)) else {
            continue;
        };
        let is_optional = entry.get("required").is_some_and(is_blank);
        let path = path_inside("", &path);
        let file = match &path {
            Some(path) if path.rsplit('/').next() != Some(".env") => reader.optional_file(path),
            _ => FoundFile::Absent,
        };
        match file {
            FoundFile::Present(text) => service.environment.extend(read_variables(&text)),
            FoundFile::Unread => {}
            FoundFile::Absent if is_optional => {}
            FoundFile::Absent => {
                service
                    .environment
                    .extend(reader.interpolation.variables.clone());
                reader.note(&place, "uses the environment set in Deply.");
            }
        }
    }
}

fn read_variables(text: &str) -> Variables {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.strip_prefix("export ").unwrap_or(line).split_once('='))
        .map(|(name, value)| (name.trim().to_owned(), unquoted(value.trim())))
        .filter(|(name, _)| !name.is_empty() && !name.contains([' ', '\0', ',']))
        .collect()
}

fn unquoted(value: &str) -> String {
    for quote in ['"', '\''] {
        if let Some((inside, _)) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.split_once(quote))
        {
            return inside.to_owned();
        }
    }
    let end = value.find(" #").unwrap_or(value.len());
    value[..end].trim_end().to_owned()
}

fn read_shared_files(
    reader: &mut Reader<'_>,
    service: &mut Service,
    (kind, directory): (&str, &str),
    value: &Value,
    definitions: &Definitions,
) {
    let entries = value.as_array().map(Vec::as_slice).unwrap_or_default();
    for entry in entries {
        let part = |key: &str| entry.get(key).and_then(scalar);
        let Some(name) = part("source").or_else(|| scalar(entry)) else {
            continue;
        };
        let place = format!("{}.{kind}", service.name);
        let Some(definition) = definitions.get(kind).and_then(|kind| kind.get(&name)) else {
            reader.reject(&place, "uses an entry that is missing in the file.");
            continue;
        };
        let target = part("target").unwrap_or_else(|| name.clone());
        let path = if target.starts_with('/') {
            target
        } else {
            format!("{directory}{target}")
        };
        if !is_container_path(&path) {
            reader.reject(&place, "has a target that is not allowed.");
            continue;
        }
        if let Some(file) = definition.get("file").and_then(Value::as_str) {
            let source = if file.starts_with(['/', '~']) {
                Some(MountSource::Server(file.to_owned()))
            } else {
                path_inside("", file).map(MountSource::Repository)
            };
            let Some(source) = source else {
                reader.reject(&place, "must use a file inside the repository.");
                continue;
            };
            service.mounts.push(Mount {
                source,
                path,
                is_read_only: true,
                holds_data: false,
                is_required: true,
            });
            continue;
        }
        let variable = definition
            .get("environment")
            .and_then(Value::as_str)
            .unwrap_or(&name);
        let text = definition
            .get("content")
            .and_then(scalar)
            .or_else(|| reader.interpolation.variables.get(variable).cloned());
        let Some(text) = text else {
            reader.reject(
                &place,
                &format!(
                    "needs the variable {}. Add it in the environment.",
                    shown(variable)
                ),
            );
            continue;
        };
        let number = |key: &str| part(key).and_then(|value| value.parse().ok());
        service.contents.push(FileContent {
            path,
            text,
            mode: part("mode")
                .and_then(|mode| u32::from_str_radix(mode.trim_start_matches("0o"), 8).ok())
                .unwrap_or(DEFAULT_FILE_MODE),
            user: number("uid").unwrap_or_default(),
            group: number("gid").unwrap_or_default(),
        });
    }
}

fn read_deploy(reader: &mut Reader<'_>, place: &str, value: &Value) {
    let Some(settings) = reader.object(place, value) else {
        return;
    };
    for (key, value) in settings {
        match key.as_str() {
            "resources" => reader.note(&format!("{place}.resources"), LIMITS),
            "replicas" if value.as_u64() == Some(1) => {}
            "replicas" => reader.note(place, "Deply starts one copy of each service."),
            _ => reader.ignore_key(place, key, value),
        }
    }
}

fn read_networks(reader: &mut Reader<'_>, service: &mut Service, place: &str, value: &Value) {
    let Value::Object(networks) = value else {
        reader.texts(place, value);
        return;
    };
    for (network, settings) in networks {
        let place = format!("{place}.{}", shown(network));
        let Some(settings) = reader.object(&place, settings) else {
            continue;
        };
        for (key, value) in settings {
            if key == "aliases" {
                for alias in reader.texts(&place, value) {
                    if is_name(&alias) {
                        service.aliases.push(alias);
                    } else {
                        reader.reject(&place, "has an alias that is not allowed.");
                    }
                }
            } else {
                reader.ignore_key(&place, key, value);
            }
        }
    }
}

fn read_dependencies(reader: &mut Reader<'_>, place: &str, value: &Value) -> Vec<Dependency> {
    let Value::Object(entries) = value else {
        return reader
            .texts(place, value)
            .into_iter()
            .map(|service| Dependency {
                service,
                condition: Condition::Started,
                is_required: true,
            })
            .collect();
    };
    let mut dependencies = Vec::new();
    for (service, settings) in entries {
        let place = format!("{place}.{}", shown(service));
        let mut condition = Condition::Started;
        let mut is_required = true;
        for (key, value) in reader.object(&place, settings).into_iter().flatten() {
            match (key.as_str(), value.as_str()) {
                ("condition", Some("service_started")) => condition = Condition::Started,
                ("condition", Some("service_healthy")) => condition = Condition::Healthy,
                ("condition", Some("service_completed_successfully")) => {
                    condition = Condition::Completed;
                }
                ("condition", _) => reader.reject(&place, "has an unknown condition."),
                ("required", _) => is_required = !is_blank(value),
                _ => reader.ignore_key(&place, key, value),
            }
        }
        dependencies.push(Dependency {
            service: service.clone(),
            condition,
            is_required,
        });
    }
    dependencies
}

fn read_health_check(reader: &mut Reader<'_>, place: &str, value: &Value) -> Option<HealthCheck> {
    let settings = reader.object(place, value)?;
    let mut check = HealthCheck::default();
    let mut is_disabled = false;
    for (key, value) in settings {
        let place = format!("{place}.{}", shown(key));
        match key.as_str() {
            "test" => {
                check.test = match value {
                    Value::Array(_) => reader.texts(&place, value),
                    _ => vec!["CMD-SHELL".to_owned(), reader.text(&place, value)?],
                };
                let kind = check.test.first().map(String::as_str);
                if !matches!(kind, Some("CMD" | "CMD-SHELL" | "NONE")) {
                    reader.reject(&place, "must start with CMD, CMD-SHELL or NONE.");
                }
            }
            "interval" => check.interval = reader.duration(&place, value),
            "timeout" => check.timeout = reader.duration(&place, value),
            "start_period" => check.start_period = reader.duration(&place, value),
            "start_interval" => check.start_interval = reader.duration(&place, value),
            "retries" => {
                check.retries = reader.text(&place, value)?.parse().ok();
                if check.retries.is_none() {
                    reader.reject(&place, "must be a number.");
                }
            }
            "disable" => is_disabled = reader.is_true(&place, value),
            _ => reader.ignore_key(&place, key, value),
        }
    }
    if is_disabled {
        check.test = vec!["NONE".to_owned()];
    }
    Some(check)
}

fn is_user(user: &str) -> bool {
    (1..=64).contains(&user.len())
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
}

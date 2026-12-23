use serde_json::Value;

use crate::{
    Condition, Dependency, HealthCheck, ImageSource, Service,
    reader::{Reader, is_blank, shown},
    sources::{is_container_path, is_name, read_build, read_image, read_mounts},
};

const NO_EFFECT: &str = "has no effect in Deply.";
const LIMITS: &str = "has no effect. The limits come from the settings of the application.";

pub fn read_service(
    reader: &mut Reader<'_>,
    name: &str,
    value: &Value,
    directory: &str,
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
            if let Some(build) = read_build(reader, &format!("{name}.build"), build, directory) {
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
    service
}

fn read_setting(reader: &mut Reader<'_>, service: &mut Service, key: &str, value: &Value) {
    let place = format!("{}.{}", service.name, shown(key));
    match key {
        "image" | "build" | "env_file" | "profiles" => {}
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
        "volumes" => service.mounts = read_mounts(reader, &place, value),
        "depends_on" => service.dependencies = read_dependencies(reader, &place, value),
        "healthcheck" => service.health_check = read_health_check(reader, &place, value),
        "networks" => read_networks(reader, service, &place, value),
        "ports" => service.has_ports = !is_blank(value),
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
        "expose" | "init" | "labels" | "annotations" | "logging" | "pull_policy" | "develop"
        | "stdin_open" | "tty" | "stop_grace_period" | "platform" => {
            if !is_blank(value) && !matches!(key, "expose" | "init") {
                reader.note(&place, NO_EFFECT);
            }
        }
        "cap_drop" => reader.note(&place, "is not needed, Deply already drops them."),
        "security_opt" if is_no_new_privileges(value) => {}
        _ if key.starts_with("x-") => {}
        _ => reader.reject_key(&service.name, key, value),
    }
}

fn read_env_file(reader: &mut Reader<'_>, service: &mut Service, value: &Value) {
    let place = format!("{}.env_file", service.name);
    let is_panel_environment = |entry: &Value| {
        let path = entry.get("path").unwrap_or(entry);
        matches!(path.as_str(), Some(".env" | "./.env"))
    };
    let is_supported = match value {
        Value::Null => return,
        Value::Array(entries) => entries.iter().all(is_panel_environment),
        entry => is_panel_environment(entry),
    };
    if is_supported {
        service
            .environment
            .clone_from(reader.interpolation.variables);
        reader.note(&place, "uses the environment set in Deply.");
    } else {
        reader.reject(
            &place,
            "only .env is supported. Deply fills it with the environment set in the panel.",
        );
    }
}

fn read_deploy(reader: &mut Reader<'_>, place: &str, value: &Value) {
    let Some(settings) = reader.object(place, value) else {
        return;
    };
    for (key, value) in settings {
        match key.as_str() {
            "resources" => reader.note(&format!("{place}.resources"), LIMITS),
            "restart_policy" | "labels" | "update_config" | "rollback_config" => {
                reader.note(&format!("{place}.{key}"), NO_EFFECT);
            }
            "replicas" if value.as_u64() == Some(1) => {}
            _ => reader.reject_key(place, key, value),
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
                reader.reject_key(&place, key, value);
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
            })
            .collect();
    };
    let mut dependencies = Vec::new();
    for (service, settings) in entries {
        let place = format!("{place}.{}", shown(service));
        let mut condition = Condition::Started;
        for (key, value) in reader.object(&place, settings).into_iter().flatten() {
            match (key.as_str(), value.as_str()) {
                ("condition", Some("service_started")) => condition = Condition::Started,
                ("condition", Some("service_healthy")) => condition = Condition::Healthy,
                ("condition", Some("service_completed_successfully")) => {
                    condition = Condition::Completed;
                }
                ("required", _) if value.as_bool() == Some(true) => {}
                ("restart", _) => reader.note(&place, "restart has no effect in Deply."),
                _ => reader.reject(&place, &format!("{} is not supported.", shown(key))),
            }
        }
        dependencies.push(Dependency {
            service: service.clone(),
            condition,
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
            _ => reader.reject_key(&place, key, value),
        }
    }
    if is_disabled {
        check.test = vec!["NONE".to_owned()];
    }
    Some(check)
}

fn is_no_new_privileges(value: &Value) -> bool {
    value.as_array().is_some_and(|options| {
        options.iter().all(|option| {
            matches!(
                option.as_str(),
                Some("no-new-privileges" | "no-new-privileges:true")
            )
        })
    })
}

fn is_user(user: &str) -> bool {
    (1..=64).contains(&user.len())
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
}

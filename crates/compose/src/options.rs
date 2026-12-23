use serde_json::Value;

use crate::{
    Options, Ulimit,
    reader::{Reader, shown},
};

const KILOBYTE: u64 = 1024;

pub fn read_option(
    reader: &mut Reader<'_>,
    options: &mut Options,
    place: &str,
    key: &str,
    value: &Value,
) -> bool {
    match key {
        "privileged" => options.is_privileged = reader.is_true(place, value),
        "read_only" => options.is_read_only = reader.is_true(place, value),
        "init" => options.init = Some(reader.is_true(place, value)),
        "tty" => options.has_terminal = reader.is_true(place, value),
        "stdin_open" => options.keeps_input_open = reader.is_true(place, value),
        "cap_add" => options.added_capabilities = capabilities(reader, place, value),
        "cap_drop" => options.dropped_capabilities = capabilities(reader, place, value),
        "security_opt" => options.security = Some(reader.one_or_more(place, value)),
        "devices" => options.devices = read_devices(reader, place, value),
        "group_add" => options.groups = reader.one_or_more(place, value),
        "dns" => options.dns = reader.one_or_more(place, value),
        "dns_search" => options.dns_search = reader.one_or_more(place, value),
        "dns_opt" => options.dns_options = reader.one_or_more(place, value),
        "extra_hosts" => options.extra_hosts = read_hosts(reader, place, value),
        "sysctls" => options.kernel_settings = reader.variables(place, value),
        "tmpfs" => {
            for entry in reader.one_or_more(place, value) {
                let (path, settings) = entry.split_once(':').unwrap_or((&entry, ""));
                options
                    .temporary_directories
                    .insert(path.to_owned(), settings.to_owned());
            }
        }
        "ulimits" => options.limits = read_limits(reader, place, value),
        "shm_size" => {
            options.shared_memory = reader.text(place, value).and_then(|text| read_size(&text));
        }
        "network_mode" => options.network = reader.text(place, value),
        "pid" => options.pid = reader.text(place, value),
        "ipc" => options.ipc = reader.text(place, value),
        "uts" => options.uts = reader.text(place, value),
        "userns_mode" => options.user_namespace = reader.text(place, value),
        "cgroup" => options.cgroup = reader.text(place, value),
        "runtime" => options.runtime = reader.text(place, value),
        "stop_signal" => options.stop_signal = reader.text(place, value),
        "domainname" => options.domain = reader.text(place, value),
        _ => return false,
    }
    true
}

fn capabilities(reader: &mut Reader<'_>, place: &str, value: &Value) -> Vec<String> {
    reader
        .one_or_more(place, value)
        .into_iter()
        .map(|name| {
            let name = name.to_uppercase();
            name.strip_prefix("CAP_").unwrap_or(&name).to_owned()
        })
        .collect()
}

fn read_devices(reader: &mut Reader<'_>, place: &str, value: &Value) -> Vec<String> {
    let entries: Vec<Value> = value.as_array().cloned().unwrap_or_default();
    let mut devices = Vec::new();
    for entry in &entries {
        match entry {
            Value::Object(device) => {
                let part = |key: &str| device.get(key).and_then(Value::as_str).unwrap_or_default();
                devices.push(format!(
                    "{}:{}:{}",
                    part("source"),
                    part("target"),
                    part("permissions")
                ));
            }
            _ => devices.extend(reader.text(place, entry)),
        }
    }
    devices
}

fn read_hosts(reader: &mut Reader<'_>, place: &str, value: &Value) -> Vec<String> {
    match value {
        Value::Object(hosts) => hosts
            .iter()
            .flat_map(|(name, address)| {
                let place = format!("{place}.{}", shown(name));
                reader
                    .one_or_more(&place, address)
                    .into_iter()
                    .map(move |address| format!("{name}:{address}"))
            })
            .collect(),
        _ => reader
            .texts(place, value)
            .into_iter()
            .map(|entry| entry.replacen('=', ":", 1))
            .collect(),
    }
}

fn read_limits(reader: &mut Reader<'_>, place: &str, value: &Value) -> Vec<Ulimit> {
    let mut limits = Vec::new();
    for (name, limit) in reader.object(place, value).into_iter().flatten() {
        let part = |key: &str| limit.get(key).unwrap_or(limit).as_i64();
        match (part("soft"), part("hard")) {
            (Some(soft), Some(hard)) => limits.push(Ulimit {
                name: name.clone(),
                soft,
                hard,
            }),
            _ => reader.reject(&format!("{place}.{}", shown(name)), "must be a number."),
        }
    }
    limits
}

fn read_size(text: &str) -> Option<i64> {
    let text = text.trim().to_lowercase();
    let digits = text
        .find(|next: char| !next.is_ascii_digit())
        .unwrap_or(text.len());
    let amount: u64 = text[..digits].parse().ok()?;
    let unit = match text[digits..].trim() {
        "" | "b" => 1,
        "k" | "kb" => KILOBYTE,
        "m" | "mb" => KILOBYTE * KILOBYTE,
        "g" | "gb" => KILOBYTE * KILOBYTE * KILOBYTE,
        _ => return None,
    };
    i64::try_from(amount.checked_mul(unit)?).ok()
}

#[cfg(test)]
mod tests {
    use super::read_size;

    #[test]
    fn reads_sizes() {
        assert_eq!(read_size("64m"), Some(64 * 1024 * 1024));
        assert_eq!(read_size("1gb"), Some(1024 * 1024 * 1024));
        assert_eq!(read_size("512"), Some(512));
        for text in ["", "m", "1.5g", "10x", "99999999999999999999g"] {
            assert_eq!(read_size(text), None, "{text}");
        }
    }
}

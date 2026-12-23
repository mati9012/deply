use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::{
    ComposeSource, ImageSource, Rejected, Service, Stack,
    reader::{Reader, is_blank, scalar, shown},
    service::read_service,
    sources::is_name,
};

const MAX_SERVICES: usize = 20;

pub fn read(source: &ComposeSource<'_>) -> Result<Stack, Rejected> {
    let mut file = parse(source.text)?;
    let mut reader = Reader::new(source.variables);
    let mut services = take_object(&mut reader, &mut file, "services");
    let mut volumes = take_object(&mut reader, &mut file, "volumes");
    let mut networks = take_object(&mut reader, &mut file, "networks");
    for (key, value) in &file {
        if !matches!(key.as_str(), "name" | "version") && !key.starts_with("x-") {
            reader.reject_key("compose", key, value);
        }
    }
    leave_out_profiles(&mut reader, &mut services);
    for (section, entries) in [
        ("volumes", &mut volumes),
        ("networks", &mut networks),
        ("services", &mut services),
    ] {
        for (name, value) in entries {
            let name = shown(name);
            let place = match section {
                "services" => name,
                _ => format!("{section}.{name}"),
            };
            reader.expand_all(&place, value);
        }
    }
    check_volumes(&mut reader, &volumes);
    check_networks(&mut reader, &networks);

    if services.is_empty() || services.len() > MAX_SERVICES {
        reader.reject(
            "services",
            &format!("must list 1 to {MAX_SERVICES} services."),
        );
    }
    let mut found = Vec::new();
    for (name, value) in &services {
        if is_name(name) {
            found.push(read_service(&mut reader, name, value, source.directory));
        } else {
            reader.reject(&shown(name), "is not an allowed service name.");
        }
    }
    check_references(&mut reader, &found, &volumes);
    let main = choose_main(&mut reader, &found, source.main_service);
    for service in &mut found {
        if service.name == main {
            for (name, value) in source.variables {
                service
                    .environment
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            }
        } else if service.has_ports {
            reader.note(
                &format!("{}.ports", service.name),
                "is not published. Only the main service has an address.",
            );
        }
    }
    let services = in_starting_order(&mut reader, found);
    for name in &reader.interpolation.missing {
        reader.notes.insert(format!(
            "{name}: is not set in the environment, so it is empty."
        ));
    }
    if reader.problems.is_empty() {
        Ok(Stack {
            main,
            services,
            notes: reader.notes.into_iter().collect(),
        })
    } else {
        Err(Rejected(reader.problems))
    }
}

fn parse(text: &str) -> Result<Map<String, Value>, Rejected> {
    let options = serde_saphyr::options! {
        strict_booleans: true,
        with_snippet: false,
    };
    let parsed: Result<Value, _> = serde_saphyr::from_str_with_options(text, options);
    match parsed {
        Ok(Value::Object(file)) => Ok(file),
        Ok(_) => Err(Rejected(vec!["compose: the file is empty.".to_owned()])),
        Err(error) => {
            let place = error.location().map_or_else(String::new, |location| {
                format!(" in line {}, column {}", location.line(), location.column())
            });
            Err(Rejected(vec![format!(
                "compose: the file is not valid YAML{place}."
            )]))
        }
    }
}

fn take_object(
    reader: &mut Reader<'_>,
    file: &mut Map<String, Value>,
    key: &str,
) -> Map<String, Value> {
    match file.remove(key) {
        Some(Value::Object(object)) => object,
        None | Some(Value::Null) => Map::new(),
        Some(_) => {
            reader.reject(key, "must be a list of settings.");
            Map::new()
        }
    }
}

fn leave_out_profiles(reader: &mut Reader<'_>, services: &mut Map<String, Value>) {
    services.retain(|name, service| {
        let has_profile = service
            .get("profiles")
            .is_some_and(|profiles| !is_blank(profiles));
        if has_profile {
            reader.note(&shown(name), "is not started, because it has a profile.");
        }
        !has_profile
    });
}

fn check_volumes(reader: &mut Reader<'_>, volumes: &Map<String, Value>) {
    for (name, value) in volumes {
        let place = format!("volumes.{}", shown(name));
        for (key, value) in reader.object(&place, value).into_iter().flatten() {
            match key.as_str() {
                "driver" if scalar(value).as_deref() == Some("local") => {}
                "name" | "labels" => {
                    reader.note(&format!("{place}.{key}"), "has no effect in Deply.");
                }
                _ => reader.reject_key(&place, key, value),
            }
        }
    }
}

fn check_networks(reader: &mut Reader<'_>, networks: &Map<String, Value>) {
    for (name, value) in networks {
        let place = format!("networks.{}", shown(name));
        for (key, value) in reader.object(&place, value).into_iter().flatten() {
            match key.as_str() {
                "driver" if scalar(value).as_deref() == Some("bridge") => {}
                "name" | "labels" => {
                    reader.note(&format!("{place}.{key}"), "has no effect in Deply.");
                }
                _ => reader.reject_key(&place, key, value),
            }
        }
    }
    if networks.len() > 1 {
        reader.note("networks", "all services share one private network.");
    }
}

fn check_references(reader: &mut Reader<'_>, services: &[Service], volumes: &Map<String, Value>) {
    for service in services {
        for mount in &service.mounts {
            if !volumes.contains_key(&mount.volume) {
                reader.reject(
                    &format!("{}.volumes", service.name),
                    "uses a volume that is missing in the volumes of the file.",
                );
            }
        }
        for dependency in &service.dependencies {
            if !services
                .iter()
                .any(|other| other.name == dependency.service)
            {
                reader.reject(
                    &format!("{}.depends_on", service.name),
                    "waits for a service that is not started.",
                );
            }
        }
    }
}

fn choose_main(reader: &mut Reader<'_>, services: &[Service], wanted: Option<&str>) -> String {
    let with_ports = |service: &&Service| service.has_ports || services.len() == 1;
    let is_built = |service: &&Service| matches!(service.image, ImageSource::Build(_));
    let name = |service: &'_ Service| service.name.clone();
    let mut candidates: Vec<String> = services.iter().filter(with_ports).map(name).collect();
    if candidates.len() > 1 {
        candidates = services
            .iter()
            .filter(with_ports)
            .filter(is_built)
            .map(name)
            .collect();
    }
    if let Some(wanted) = wanted {
        candidates = services
            .iter()
            .map(name)
            .filter(|name| name == wanted)
            .collect();
        if candidates.is_empty() {
            reader.reject(
                "main service",
                &format!("{} is not a started service.", shown(wanted)),
            );
        }
    } else if candidates.len() != 1 && !services.is_empty() {
        let names: Vec<&str> = services
            .iter()
            .map(|service| service.name.as_str())
            .collect();
        reader.reject(
            "main service",
            &format!(
                "choose which service gets the address in the settings: {}.",
                names.join(", ")
            ),
        );
    }
    candidates.into_iter().next().unwrap_or_default()
}

fn in_starting_order(reader: &mut Reader<'_>, mut waiting: Vec<Service>) -> Vec<Service> {
    let mut ordered: Vec<Service> = Vec::new();
    let mut started = BTreeSet::new();
    while !waiting.is_empty() {
        let (ready, blocked): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|service| {
            service
                .dependencies
                .iter()
                .all(|dependency| started.contains(&dependency.service))
        });
        if ready.is_empty() {
            if reader.problems.is_empty() {
                reader.reject("depends_on", "the services wait for each other.");
            }
            break;
        }
        started.extend(ready.iter().map(|service| service.name.clone()));
        ordered.extend(ready);
        waiting = blocked;
    }
    ordered
}

#[cfg(test)]
mod tests {
    use crate::{ComposeSource, Condition, ImageSource, Rejected, Stack, Variables};

    fn read(text: &str) -> Result<Stack, Rejected> {
        let variables = Variables::from([
            ("DB_PASSWORD".to_owned(), "s3cret-value".to_owned()),
            ("EXTRA".to_owned(), "panel".to_owned()),
        ]);
        Stack::read(&ComposeSource {
            text,
            directory: "",
            main_service: None,
            variables: &variables,
        })
    }

    fn problems(text: &str) -> String {
        read(text)
            .err()
            .map_or_else(String::new, |rejected| rejected.0.join("\n"))
    }

    const SHOP: &str = "
x-common: &common
  restart: unless-stopped
services:
  web:
    <<: *common
    build: ./web
    ports: ['8080:3000']
    environment:
      DATABASE_URL: postgres://app:${DB_PASSWORD}@db/app
      DEBUG: yes
    depends_on:
      db: {condition: service_healthy}
      migrate: {condition: service_completed_successfully}
  migrate:
    build: {context: ., dockerfile: tools/Dockerfile, args: [MODE=fast]}
    command: sh -c 'migrate up'
    depends_on: [db]
  db:
    image: postgres:17-alpine
    container_name: shop-db
    ports: ['5432:5432']
    environment: [POSTGRES_PASSWORD=$DB_PASSWORD, EXTRA]
    volumes: ['data:/var/lib/postgresql/data']
    healthcheck: {test: pg_isready, interval: 5s, retries: 3}
  debug:
    image: busybox
    privileged: true
    profiles: [debug]
volumes:
  data:
";

    #[test]
    fn reads_an_ordinary_file() {
        let stack = match read(SHOP) {
            Ok(stack) => stack,
            Err(rejected) => unreachable!("{rejected}"),
        };
        assert_eq!(stack.main, "web");
        let names: Vec<_> = stack
            .services
            .iter()
            .map(|service| service.name.as_str())
            .collect();
        assert_eq!(names, ["db", "migrate", "web"]);
        let [db, migrate, web] = &stack.services[..] else {
            unreachable!()
        };
        assert_eq!(db.image, ImageSource::Pull("postgres:17-alpine".to_owned()));
        assert_eq!(db.aliases, ["db", "shop-db"]);
        assert_eq!(db.environment["POSTGRES_PASSWORD"], "s3cret-value");
        assert_eq!(db.environment["EXTRA"], "panel");
        assert_eq!(db.mounts[0].volume, "data");
        assert_eq!(migrate.command.as_deref().map(<[String]>::len), Some(3));
        assert!(!migrate.environment.contains_key("DB_PASSWORD"));
        assert_eq!(
            web.environment["DATABASE_URL"],
            "postgres://app:s3cret-value@db/app"
        );
        assert_eq!(web.environment["DEBUG"], "yes");
        assert_eq!(web.environment["EXTRA"], "panel");
        assert_eq!(web.dependencies[0].condition, Condition::Healthy);
        assert!(stack.notes.iter().any(|note| note.starts_with("db.ports:")));
        assert!(stack.notes.iter().any(|note| note.starts_with("debug:")));
    }

    #[test]
    fn stops_at_settings_that_reach_the_server() {
        for (setting, expected) in [
            ("privileged: true", "web: privileged"),
            ("network_mode: host", "web: network_mode"),
            ("pid: host", "web: pid"),
            ("ipc: host", "web: ipc"),
            ("cap_add: [SYS_ADMIN]", "web: cap_add"),
            ("devices: [/dev/kvm]", "web: devices"),
            ("security_opt: [seccomp=unconfined]", "web: security_opt"),
            ("extends: {file: ../other.yml}", "web: extends"),
            ("volumes_from: [db]", "web: volumes_from"),
            ("env_file: ../../.env", "web.env_file"),
            (
                "volumes: ['/var/run/docker.sock:/var/run/docker.sock']",
                "web.volumes[0]",
            ),
            ("volumes: ['./data:/data']", "web.volumes[0]"),
            ("volumes: ['${NONE:-/}:/data']", "web.volumes[0]"),
            ("volumes: ['data:/data:ro,shared']", "web.volumes[0]"),
            ("volumes: ['data:/data']", "web.volumes: uses a volume"),
            (
                "volumes: [{type: bind, source: /, target: /host}]",
                "web.volumes[0]",
            ),
            (
                "volumes: [{type: volume, source: a, target: '/x:/y'}]",
                "web.volumes[0]",
            ),
            ("volumes: [/data]", "web.volumes[0]"),
            ("build: {context: ../..}", "web.build.context"),
            (
                "build: {context: ., dockerfile: ../../x}",
                "web.build.dockerfile",
            ),
            (
                "build: {context: ., network: host}",
                "web.build.network: network",
            ),
            ("build: https://evil.example/x.git", "web.build"),
            ("deploy: {replicas: 3}", "web.deploy: replicas"),
            ("container_name: 'a b'", "web.container_name"),
            ("depends_on: [ghost]", "web.depends_on: waits"),
            ("depends_on: [web]", "wait for each other"),
        ] {
            let text = format!("services:\n  web:\n    image: nginx\n    {setting}\n");
            let found = problems(&text);
            assert!(found.contains(expected), "{setting}: {found}");
        }
    }

    #[test]
    fn stops_at_shared_volumes_and_networks() {
        for section in [
            "volumes: {data: {external: true}}",
            "volumes: {data: {driver_opts: {type: none, o: bind, device: /}}}",
            "volumes: {data: {driver: nfs}}",
            "networks: {web: {external: true}}",
            "networks: {web: {driver: host}}",
            "secrets: {key: {file: /etc/shadow}}",
            "configs: {key: {file: /etc/shadow}}",
            "include: [../other.yml]",
        ] {
            let text = format!("services: {{web: {{image: nginx}}}}\n{section}\n");
            assert!(problems(&text).contains("is not supported"), "{section}");
        }
    }

    #[test]
    fn harmless_values_are_accepted() {
        assert_eq!(
            problems(
                "services: {web: {image: nginx, privileged: false, cap_add: [], tty: true, security_opt: [no-new-privileges], cap_drop: [ALL]}}"
            ),
            ""
        );
    }

    #[test]
    fn never_repeats_the_value_of_a_variable() {
        for setting in [
            "image: 'x y ${DB_PASSWORD}'",
            "image: nginx\n    volumes: ['/${DB_PASSWORD}:/a']",
            "image: nginx\n    user: 'a b ${DB_PASSWORD}'",
            "image: nginx\n    depends_on: ['${DB_PASSWORD}']",
            "image: nginx\n    volumes: ['${DB_PASSWORD}:/a']",
            "image: nginx\n    environment: ['${DB_PASSWORD}']",
        ] {
            let result = read(&format!("services:\n  web:\n    {setting}\n"));
            let shown = match result {
                Ok(stack) => stack.notes.join("\n"),
                Err(rejected) => rejected.to_string(),
            };
            assert!(!shown.contains("s3cret"), "{setting}: {shown}");
        }
    }

    #[test]
    fn asks_for_the_main_service() {
        let text = "services: {a: {image: nginx}, b: {image: nginx}}";
        assert!(problems(text).contains("a, b"));
    }

    #[test]
    fn broken_files_are_explained() {
        assert!(problems("services: [").contains("not valid YAML in line 1"));
        assert!(problems("").contains("empty"));
        assert!(problems("services: {}").contains("1 to 20"));
        assert!(problems("services: {a: 5}").contains("a: must be"));
        let bomb = "a: &a [x,x,x,x,x,x,x,x,x,x]\nb: &b [*a,*a,*a,*a,*a,*a,*a,*a,*a,*a]\nc: &c [*b,*b,*b,*b,*b,*b,*b,*b,*b,*b]\nd: &d [*c,*c,*c,*c,*c,*c,*c,*c,*c,*c]\ne: &e [*d,*d,*d,*d,*d,*d,*d,*d,*d,*d]\nf: [*e,*e,*e,*e,*e,*e,*e,*e,*e,*e]\n";
        assert!(problems(bomb).contains("not valid YAML"));
    }
}

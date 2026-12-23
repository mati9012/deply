use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::{
    ComposeSource, ImageSource, MountSource, Rejected, Service, Stack, Variables,
    document::{has_profile, load},
    reader::{Reader, scalar, shown},
    service::read_service,
    sources::is_name,
};

const MAX_SERVICES: usize = 50;

pub fn missing_files(source: &ComposeSource<'_>) -> Vec<String> {
    let mut reader = Reader::new(source.variables, source.files);
    match read_with(&mut reader, source) {
        Ok(_) | Err(_) => reader.missing_files.into_iter().collect(),
    }
}

pub fn read(source: &ComposeSource<'_>) -> Result<Stack, Rejected> {
    let mut reader = Reader::new(source.variables, source.files);
    let (main, services) = read_with(&mut reader, source)?;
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

fn read_with(
    reader: &mut Reader<'_>,
    source: &ComposeSource<'_>,
) -> Result<(String, Vec<Service>), Rejected> {
    let mut document = load(reader, source)?;
    let mut services = reader.section(&mut document, "services");
    let volumes = reader.section(&mut document, "volumes");
    let networks = reader.section(&mut document, "networks");
    leave_out_profiles(reader, &mut services);
    check_networks(reader, &networks);
    if services.is_empty() || services.len() > MAX_SERVICES {
        reader.reject(
            "services",
            &format!("must list 1 to {MAX_SERVICES} services."),
        );
    }
    let mut found = Vec::new();
    for (name, value) in &services {
        if is_name(name) {
            found.push(read_service(reader, name, value, &document));
        } else {
            reader.reject(&shown(name), "is not an allowed service name.");
        }
    }
    name_links(&mut found);
    share_built_images(&mut found);
    find_volumes(reader, &mut found, &volumes);
    share_mounts(&mut found);
    check_dependencies(reader, &mut found);
    for service in &found {
        if controls_server(service) {
            reader.note(
                &service.name,
                "gets full control of the containers on this server.",
            );
        }
    }
    let main = choose_main(reader, &found, source);
    for service in &mut found {
        if service.name == main {
            for (name, value) in source.variables {
                service
                    .environment
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            }
        } else if !service.ports.is_empty() {
            reader.note(
                &format!("{}.ports", service.name),
                "is not published. A service gets an address in the settings.",
            );
        }
    }
    let services = in_starting_order(reader, found);
    Ok((main, services))
}

fn leave_out_profiles(reader: &mut Reader<'_>, services: &mut Map<String, Value>) {
    services.retain(|name, service| {
        let has_profile = has_profile(service);
        if has_profile {
            reader.note(&shown(name), "is not started, because it has a profile.");
        }
        !has_profile
    });
}

fn share_mounts(services: &mut [Service]) {
    let known: Vec<_> = services
        .iter()
        .map(|service| (service.name.clone(), service.mounts.clone()))
        .collect();
    for service in services {
        for name in &service.shared_mounts {
            let mounts = known
                .iter()
                .filter(|(other, _)| other == name)
                .flat_map(|(_, mounts)| mounts);
            for mount in mounts {
                if service.mounts.iter().all(|other| other.path != mount.path) {
                    service.mounts.push(mount.clone());
                }
            }
        }
    }
}

fn name_links(services: &mut [Service]) {
    let links: Vec<_> = services
        .iter_mut()
        .flat_map(|service| std::mem::take(&mut service.links))
        .collect();
    for (target, alias) in links {
        for service in services.iter_mut() {
            if service.name == target && is_name(&alias) && !service.aliases.contains(&alias) {
                service.aliases.push(alias.clone());
            }
        }
    }
}

fn share_built_images(services: &mut [Service]) {
    let built: Vec<_> = services
        .iter()
        .filter_map(|service| Some((service.built_image.clone()?, service.image.clone())))
        .collect();
    for service in services {
        if let ImageSource::Pull(image) = &service.image
            && let Some((_, source)) = built.iter().find(|(name, _)| name == image)
        {
            service.image = source.clone();
        }
    }
}

fn find_volumes(reader: &mut Reader<'_>, services: &mut [Service], volumes: &Map<String, Value>) {
    for service in services {
        let anonymous = format!("{}-", service.name);
        for mount in &mut service.mounts {
            let MountSource::Volume(volume) = &mut mount.source else {
                continue;
            };
            let Some(settings) = volumes.get(&volume.name) else {
                if !volume.name.starts_with(&anonymous) {
                    reader.reject(
                        &format!("{}.volumes", service.name),
                        "uses a volume that is missing in the volumes of the file.",
                    );
                }
                continue;
            };
            let text = |key: &str| settings.get(key).and_then(scalar);
            if settings
                .get("external")
                .is_some_and(|value| value.is_object() || value.as_bool() == Some(true))
            {
                let name = text("name").unwrap_or_else(|| volume.name.clone());
                mount.source = MountSource::SharedVolume(name);
                continue;
            }
            volume.driver = text("driver");
            volume.driver_options = settings
                .get("driver_opts")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| Some((name.clone(), scalar(value)?)))
                .collect::<Variables>();
        }
    }
}

fn controls_server(service: &Service) -> bool {
    service.options.is_privileged
        || service.mounts.iter().any(|mount| {
            matches!(&mount.source, MountSource::Server(path) if path.ends_with("docker.sock"))
        })
}

fn check_networks(reader: &mut Reader<'_>, networks: &Map<String, Value>) {
    let has_settings = networks.values().any(|network| {
        network
            .as_object()
            .is_some_and(|settings| !settings.is_empty())
    });
    if networks.len() > 1 || has_settings {
        reader.note("networks", "all services share one private network.");
    }
}

fn check_dependencies(reader: &mut Reader<'_>, services: &mut [Service]) {
    let names: BTreeSet<String> = services
        .iter()
        .map(|service| service.name.clone())
        .collect();
    for service in services {
        let is_missing = service
            .dependencies
            .iter()
            .any(|dependency| dependency.is_required && !names.contains(&dependency.service));
        if is_missing {
            reader.reject(
                &format!("{}.depends_on", service.name),
                "waits for a service that is not started.",
            );
        }
        service
            .dependencies
            .retain(|dependency| names.contains(&dependency.service));
        for mode in [
            &service.options.network,
            &service.options.pid,
            &service.options.ipc,
        ] {
            let Some(other) = mode
                .as_deref()
                .and_then(|mode| mode.strip_prefix("service:"))
            else {
                continue;
            };
            if !names.contains(other) {
                reader.reject(&service.name, "joins a service that is not started.");
            } else if service
                .dependencies
                .iter()
                .all(|dependency| dependency.service != other)
            {
                service.dependencies.push(crate::Dependency {
                    service: other.to_owned(),
                    condition: crate::Condition::Started,
                    is_required: true,
                });
            }
        }
    }
}

fn choose_main(
    reader: &mut Reader<'_>,
    services: &[Service],
    source: &ComposeSource<'_>,
) -> String {
    if let Some(wanted) = source.main_service {
        if !services.iter().any(|service| service.name == wanted) {
            reader.reject(
                "main service",
                &format!("{} is not a started service.", shown(wanted)),
            );
        }
        return wanted.to_owned();
    }
    let mut candidates: Vec<&Service> = services
        .iter()
        .filter(|service| !service.ports.is_empty() || services.len() == 1)
        .collect();
    let uses_port = |service: &&Service| {
        source
            .port
            .is_some_and(|port| service.ports.contains(&port))
    };
    let is_built = |service: &&Service| matches!(service.image, ImageSource::Build(_));
    for is_better in [&is_built as &dyn Fn(&&Service) -> bool, &uses_port] {
        if candidates.len() > 1 && candidates.iter().any(is_better) {
            candidates.retain(|service| is_better(service));
        }
    }
    if let [main] = candidates[..] {
        return main.name.clone();
    }
    if !services.is_empty() {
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
    String::new()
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
    use crate::{
        ComposeSource, Condition, ImageSource, MountSource, Rejected, RepositoryFiles, Service,
        Stack, Variables,
    };

    fn read(text: &str) -> Result<Stack, Rejected> {
        read_files(&[("compose.yml", text)])
    }

    fn read_files(files: &[(&str, &str)]) -> Result<Stack, Rejected> {
        let files: RepositoryFiles = files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), Some((*text).to_owned())))
            .collect();
        let variables = Variables::from([
            ("DB_PASSWORD".to_owned(), "s3cret-value".to_owned()),
            ("EXTRA".to_owned(), "panel".to_owned()),
        ]);
        Stack::read(&ComposeSource {
            path: "compose.yml",
            files: &files,
            main_service: None,
            port: Some(3000),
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
        assert!(
            matches!(&db.mounts[0].source, MountSource::Volume(volume) if volume.name == "data")
        );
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

    fn service(stack: &Stack, name: &str) -> Service {
        stack
            .services
            .iter()
            .find(|service| service.name == name)
            .cloned()
            .unwrap_or_default()
    }

    fn accepted(files: &[(&str, &str)]) -> Stack {
        match read_files(files) {
            Ok(stack) => stack,
            Err(rejected) => unreachable!("{rejected}"),
        }
    }

    #[test]
    fn accepts_settings_that_reach_the_server() {
        let stack = accepted(&[(
            "compose.yml",
            "
services:
  web:
    image: localhost:5000/web
    ports: [3000]
    privileged: true
    cap_add: [CAP_SYS_ADMIN]
    cap_drop: [all]
    devices: ['/dev/kvm:/dev/kvm']
    security_opt: [seccomp=unconfined]
    network_mode: service:db
    pid: host
    shm_size: 64m
    ulimits: {nofile: 1024}
    extra_hosts: {api.local: 10.0.0.1}
    tmpfs: ['/tmp:size=1m']
    labels: {a: b}
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
      - /srv/files:/files
      - ./site:/site:ro
      - {type: bind, source: ./uploads, target: /uploads}
      - /cache
      - shared:/shared
  db: {image: postgres, volumes_from: [web], deploy: {replicas: 3}}
volumes: {shared: {external: true, name: common}}
networks: {proxy: {external: true}}
",
        )]);
        let web = service(&stack, "web");
        assert_eq!(
            web.image,
            ImageSource::Pull("localhost:5000/web:latest".to_owned())
        );
        assert!(web.options.is_privileged);
        assert_eq!(web.options.added_capabilities, ["SYS_ADMIN"]);
        assert_eq!(web.options.dropped_capabilities, ["ALL"]);
        assert_eq!(web.options.extra_hosts, ["api.local:10.0.0.1"]);
        assert_eq!(web.options.shared_memory, Some(64 * 1024 * 1024));
        assert_eq!(web.options.limits[0].hard, 1024);
        assert_eq!(web.dependencies[0].service, "db");
        let mounts: Vec<_> = web
            .mounts
            .iter()
            .map(|mount| (format!("{:?}", mount.source), mount.holds_data))
            .collect();
        for (position, (source, holds_data)) in [
            ("Server(\"/var/run/docker.sock\")", false),
            ("Server(\"/srv/files\")", true),
            ("Repository(\"site\")", false),
            ("Repository(\"uploads\")", true),
            ("Volume(Volume { name: \"web-cache\"", true),
            ("SharedVolume(\"common\")", true),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(mounts[position].0.starts_with(source), "{mounts:?}");
            assert_eq!(mounts[position].1, holds_data, "{source}");
        }
        assert_eq!(service(&stack, "db").mounts, web.mounts);
        let notes = stack.notes.join("\n");
        for note in [
            "web: gets full control",
            "web.labels:",
            "db.deploy: Deply starts one",
            "networks:",
        ] {
            assert!(notes.contains(note), "{notes}");
        }
    }

    #[test]
    fn joins_several_files() {
        let stack = accepted(&[
            (
                "compose.yml",
                "
include: [infra/data.yml]
services:
  migrate: {image: shop-api, pull_policy: never, depends_on: [db]}
  api:
    image: shop-api
    build: {context: ., dockerfile: api/Dockerfile}
    ports: ['4000:4000']
    links: ['db:storage']
    env_file: [api/settings.txt, .env]
    secrets: [token]
    configs: [{source: site, target: /etc/site.conf, mode: '0440'}]
  web:
    extends: {file: common/base.yml, service: base}
    build: web
    ports: ['${WEB_PORT:-3000}:3000']
    environment: [MODE=own]
secrets: {token: {environment: DB_PASSWORD}}
configs: {site: {content: 'password ${DB_PASSWORD}'}}
",
            ),
            (
                "infra/data.yml",
                "
services:
  db: {image: postgres, volumes: ['data:/data', './init.sql:/init.sql:ro'], secrets: [key]}
volumes: {data: }
secrets: {key: {file: key.txt}}
",
            ),
            (
                "common/base.yml",
                "services: {base: {environment: {MODE: base, LEVEL: '1'}, volumes: ['./site:/site']}}",
            ),
            (
                "api/settings.txt",
                "# note\nexport A='one # two'\nB=three # note\n",
            ),
        ]);
        assert_eq!(stack.main, "web");
        let api = service(&stack, "api");
        assert_eq!(service(&stack, "migrate").image, api.image);
        assert_eq!(api.environment["A"], "one # two");
        assert_eq!(api.environment["B"], "three");
        assert_eq!(api.environment["EXTRA"], "panel");
        assert_eq!(api.contents[0].path, "/etc/site.conf");
        assert_eq!(api.contents[0].text, "password s3cret-value");
        assert_eq!(api.contents[0].mode, 0o440);
        assert_eq!(api.contents[1].path, "/run/secrets/token");
        assert!(!format!("{api:?}").contains("password s3cret"));
        let db = service(&stack, "db");
        assert_eq!(db.aliases, ["db", "storage"]);
        assert_eq!(
            db.mounts[1].source,
            MountSource::Repository("infra/init.sql".to_owned())
        );
        assert_eq!(
            db.mounts[2].source,
            MountSource::Repository("infra/key.txt".to_owned())
        );
        assert!(db.mounts[2].is_required);
        let web = service(&stack, "web");
        assert_eq!(web.environment["MODE"], "own");
        assert_eq!(web.environment["LEVEL"], "1");
        assert_eq!(
            web.mounts[0].source,
            MountSource::Repository("common/site".to_owned())
        );
    }

    #[test]
    fn asks_for_the_files_it_needs() {
        let mut files = RepositoryFiles::from([(
            "compose.yml".to_owned(),
            Some("include: [a.yml]\nservices: {web: {image: x, env_file: web.txt}}".to_owned()),
        )]);
        let variables = Variables::new();
        let missing = |files: &RepositoryFiles| {
            Stack::missing_files(&ComposeSource {
                path: "compose.yml",
                files,
                main_service: None,
                port: None,
                variables: &variables,
            })
        };
        assert_eq!(missing(&files), ["a.yml", "web.txt"]);
        files.insert("web.txt".to_owned(), None);
        files.insert("a.yml".to_owned(), Some("include: [a.yml]".to_owned()));
        assert_eq!(missing(&files), Vec::<String>::new());
    }

    #[test]
    fn explains_what_cannot_work() {
        for (setting, expected) in [
            (
                "volumes: ['../data:/data']",
                "web.volumes[0]: must be a path inside",
            ),
            ("volumes: ['data:/data']", "web.volumes: uses a volume"),
            ("build: {context: ../..}", "web.build.context"),
            (
                "build: {context: ., dockerfile: ../../x}",
                "web.build.dockerfile",
            ),
            ("container_name: 'a b'", "web.container_name"),
            ("depends_on: [ghost]", "web.depends_on: waits"),
            ("depends_on: [web]", "wait for each other"),
            ("network_mode: 'service:ghost'", "web: joins a service"),
            ("extends: ghost", "extends: uses a service"),
            ("extends: web", "extends: uses a service"),
            ("secrets: [ghost]", "web.secrets: uses an entry"),
        ] {
            let text = format!("services:\n  web:\n    image: nginx\n    {setting}\n");
            let found = problems(&text);
            assert!(found.contains(expected), "{setting}: {found}");
        }
        let endless = problems("include: [compose.yml]\nservices: {web: {image: nginx}}");
        assert!(endless.contains("nested too deeply"), "{endless}");
        let missing =
            problems("services: {web: {image: x, secrets: [a]}}\nsecrets: {a: {external: true}}");
        assert!(missing.contains("needs the variable a"), "{missing}");
    }

    #[test]
    fn never_repeats_the_value_of_a_variable() {
        for setting in [
            "image: 'x y ${DB_PASSWORD}'",
            "image: nginx\n    volumes: ['../${DB_PASSWORD}:/a']",
            "image: nginx\n    network_mode: 'service:${DB_PASSWORD}'",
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
        assert!(problems("services: {}").contains("1 to 50"));
        assert!(problems("services: {a: 5}").contains("a: must be"));
        let bomb = "a: &a [x,x,x,x,x,x,x,x,x,x]\nb: &b [*a,*a,*a,*a,*a,*a,*a,*a,*a,*a]\nc: &c [*b,*b,*b,*b,*b,*b,*b,*b,*b,*b]\nd: &d [*c,*c,*c,*c,*c,*c,*c,*c,*c,*c]\ne: &e [*d,*d,*d,*d,*d,*d,*d,*d,*d,*d]\nf: [*e,*e,*e,*e,*e,*e,*e,*e,*e,*e]\n";
        assert!(problems(bomb).contains("not valid YAML"));
    }
}

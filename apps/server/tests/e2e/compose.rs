use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};

use crate::{
    harness::{Owner, Stack, docker, text, website},
    panel::run_browser_test,
};

const PASSWORD: &str = "panel-secret-value";
const DATABASE: &str = "
  db:
    image: POSTGRES
    container_name: shop-db
    ports: ['5432:5432']
    environment:
      POSTGRES_PASSWORD: ${DB_PASSWORD:?needed}
      POSTGRES_USER: app
      MARK: 'one'
    volumes: ['data:/var/lib/postgresql']
    healthcheck: {test: 'pg_isready --host 127.0.0.1 --username app', interval: 1s, retries: 60}
volumes:
  data:
";
const SHOP: &str = "
services:
  web:
    build: .
    ports: ['8080:3000']
    environment: {DATABASE_URL: 'postgres://app:${DB_PASSWORD}@db/app'}
    depends_on:
      db: {condition: service_healthy}
      migrate: {condition: service_completed_successfully}
  worker:
    build: {context: ./tools, args: {GREETING: hello}}
    depends_on: [db]
  migrate:
    image: POSTGRES
    command: psql --host shop-db --username app --command 'CREATE TABLE IF NOT EXISTS notes (note TEXT)'
    environment: {PGPASSWORD: $DB_PASSWORD}
    depends_on: {db: {condition: service_healthy}}
";
const WORKER: &str = "FROM scratch
ADD base.tar /
ARG GREETING
RUN echo $GREETING > /greeting
CMD [\"sh\", \"-c\", \"while true; do cat /greeting; sleep 1; done\"]
";

fn compose_file(text: &str) -> Result<String> {
    Ok(text.replace("POSTGRES\n", &format!("{}\n", Stack::postgres_image()?)))
}

fn shop() -> Result<String> {
    compose_file(&format!("{SHOP}{DATABASE}"))
}

fn web(version: &str) -> String {
    website(version).replace(
        "CMD [\"httpd\", \"-f\", \"-p\", \"3000\", \"-h\", \"/www\"]",
        "CMD [\"sh\", \"-c\", \"nc -z db 5432 && echo url $DATABASE_URL && exec httpd -f -p 3000 -h /www\"]",
    )
}

fn publish(stack: &Stack, dockerfile: &str, compose: &str) -> Result<()> {
    stack.publish_files(
        "user/shop",
        &[
            ("Dockerfile", dockerfile),
            ("tools/Dockerfile", WORKER),
            ("docker-compose.yml", compose),
            (".dockerignore", "docker-compose.yml\n"),
        ],
    )?;
    Ok(())
}

pub async fn create(owner: &Owner<'_>, settings: &Value) -> Result<Value> {
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let mut body = json!({
        "name": "web", "repository": "user/shop", "branch": "main", "port": 3000,
        "health_path": "/health", "memory_mb": 256, "cpu_millis": 500, "source": "compose"
    });
    for (key, value) in settings.as_object().context("no settings")? {
        body[key] = value.clone();
    }
    let path = format!("/api/v1/projects/{}/apps", text(&project, "id")?);
    owner.create(&path, &body).await
}

async fn set_password(owner: &Owner<'_>, application_id: &str) -> Result<()> {
    let saved = owner
        .call(
            Method::PUT,
            &format!("/api/v1/apps/{application_id}/environment/DB_PASSWORD"),
            Some(&json!({ "value": PASSWORD, "is_secret": true })),
        )
        .await?;
    ensure!(saved.status().is_success(), "the secret was not saved");
    Ok(())
}

pub fn container(stack: &Stack, role: &str, ending: &str) -> Result<String> {
    let containers = stack.containers(role)?;
    containers
        .iter()
        .find(|name| name.ends_with(ending))
        .cloned()
        .with_context(|| format!("no {ending} in {containers:?}"))
}

fn inspect(container: &str, format: &str) -> Result<String> {
    docker(&["inspect", "--format", format, container])
}

fn identity(container: &str) -> Result<String> {
    inspect(container, "{{.Id}} {{.State.StartedAt}}")
}

pub fn run_sql(database: &str, sql: &str) -> Result<String> {
    docker(&[
        "exec",
        database,
        "psql",
        "--username",
        "app",
        "--tuples-only",
        "--no-align",
        "--command",
        sql,
    ])
}

async fn states(owner: &Owner<'_>, application_id: &str) -> Result<Vec<(String, String)>> {
    let services = owner
        .get(&format!("/api/v1/apps/{application_id}/services"))
        .await?;
    services
        .as_array()
        .context("no services")?
        .iter()
        .map(|service| Ok((text(service, "name")?, text(service, "state")?)))
        .collect()
}

fn expected(states: &[(&str, &str)]) -> Vec<(String, String)> {
    states
        .iter()
        .map(|(name, state)| ((*name).to_owned(), (*state).to_owned()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stack_is_isolated_and_keeps_its_data() -> Result<()> {
    let mut stack = Stack::start().await?;
    let cookie = {
        let owner = stack.register().await?;
        publish(&stack, &web("v1"), &shop()?)?;
        let application = create(&owner, &json!({})).await?;
        let id = text(&application, "id")?;
        let hostname = text(&application, "hostname")?;

        let unset = owner.deploy(&id).await?;
        assert_eq!(unset["failure_code"], "compose_rejected");
        assert!(text(&unset, "failure_message")?.contains("DB_PASSWORD"));
        assert_eq!(stack.application_containers()?.len(), 0);

        set_password(&owner, &id).await?;
        let first = owner.deploy_live(&id).await?;
        let first_id = text(&first, "id")?;
        assert_eq!(stack.visit(&hostname, "/").await?.1, "v1");
        let log = owner.logs(&first_id).await?;
        for line in [
            "Found db, migrate, worker, web in docker-compose.yml. web gets the address.",
            "db.ports: is not published.",
        ] {
            assert!(log.contains(line), "{log}");
        }
        assert!(!log.contains(PASSWORD), "{log}");
        assert!(first.get("compose").is_none());
        let running = [
            ("web", "running"),
            ("db", "healthy"),
            ("migrate", "finished"),
            ("worker", "running"),
        ];
        assert_eq!(states(&owner, &id).await?, expected(&running));

        let database = container(&stack, "data", "-db")?;
        let web_container = format!("{}-app-{first_id}", stack.instance);
        let worker = format!("{web_container}-worker");
        run_sql(&database, "INSERT INTO notes VALUES ('kept')")?;
        assert_isolated(&stack, &web_container, &database, &worker)?;
        assert_eq!(docker(&["exec", &worker, "cat", "/greeting"])?, "hello");
        let environment = inspect(&worker, "{{.Config.Env}}")?;
        assert!(!environment.contains(PASSWORD), "{environment}");

        let before = identity(&database)?;
        publish(&stack, &web("v2"), &shop()?)?;
        let failures = visit_during(&stack, &hostname, owner.deploy_live(&id)).await?;
        assert_eq!(failures, 0);
        assert_eq!(stack.visit(&hostname, "/").await?.1, "v2");
        assert_eq!(identity(&database)?, before);
        assert_eq!(run_sql(&database, "SELECT note FROM notes")?, "kept");
        assert_eq!(states(&owner, &id).await?, expected(&running));
        wait_until_retired(&stack, 3, 1).await?;

        let changed = shop()?.replace("MARK: 'one'", "MARK: 'two'");
        publish(
            &stack,
            "FROM scratch\nADD base.tar /\nCMD [\"sh\", \"-c\", \"echo url $DATABASE_URL; exit 3\"]\n",
            &changed,
        )?;
        let failed = owner.deploy(&id).await?;
        assert_eq!(failed["failure_code"], "application_exited");
        let log = owner.logs(&text(&failed, "id")?).await?;
        assert!(
            log.contains("web | url postgres://app:••••••@db/app"),
            "{log}"
        );
        assert!(!log.contains(PASSWORD), "{log}");
        assert_eq!(stack.visit_when_ready(&hostname, "/").await?, "v2");
        assert!(inspect(&database, "{{.Config.Env}}")?.contains("MARK=one"));
        assert_eq!(states(&owner, &id).await?.len(), 4);
        assert_eq!(stack.containers("data")?.len(), 1);

        publish(&stack, &web("v3"), &changed)?;
        owner.deploy_live(&id).await?;
        assert!(inspect(&database, "{{.Config.Env}}")?.contains("MARK=two"));
        assert_eq!(run_sql(&database, "SELECT note FROM notes")?, "kept");

        let app = format!("/api/v1/apps/{id}");
        assert_eq!(
            owner.command(&format!("{app}/stop")).await?,
            StatusCode::NO_CONTENT
        );
        assert_eq!(inspect(&database, "{{.State.Running}}")?, "false");
        assert!(
            states(&owner, &id)
                .await?
                .iter()
                .all(|(_, state)| state == "stopped")
        );
        assert_eq!(
            owner.command(&format!("{app}/start")).await?,
            StatusCode::NO_CONTENT
        );
        assert_eq!(stack.visit_when_ready(&hostname, "/").await?, "v3");
        wait_until_retired(&stack, 3, 1).await?;
        assert_known_by_own_address(&database, &container(&stack, "app", "-worker")?)?;

        let restored = owner
            .start_deployment(&format!("/api/v1/deployments/{first_id}/restore"))
            .await?;
        let restored = owner
            .wait_for_status(&restored, &["live", "failed"])
            .await?;
        assert_eq!(restored["status"], "live", "{restored}");
        assert_eq!(stack.visit(&hostname, "/").await?.1, "v1");
        assert_eq!(run_sql(&database, "SELECT note FROM notes")?, "kept");
        owner.cookie
    };

    stack.crash_server().await?;
    let worker = container(&stack, "app", "-worker")?;
    docker(&["rm", "--force", &worker])?;
    let database = container(&stack, "data", "-db")?;
    let home = inspect(&database, "{{.HostConfig.NetworkMode}}")?;
    docker(&["network", "disconnect", &home, &database])?;
    docker(&["network", "connect", "--alias", "db", &home, &database])?;
    docker(&[
        "network",
        "create",
        "--label",
        &format!("deply.instance={}", stack.instance),
        "--label",
        "deply.deployment=lost",
        &format!("{}-stack-lost", stack.instance),
    ])?;
    stack.start_server().await?;
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    assert_eq!(inspect(&worker, "{{.State.Running}}")?, "true");
    assert_known_by_own_address(&database, &worker)?;
    assert!(
        docker(&[
            "network",
            "inspect",
            &format!("{}-stack-lost", stack.instance)
        ])
        .is_err()
    );

    let applications = owner.get("/api/v1/apps").await?;
    let id = text(&applications[0], "id")?;
    stack.publish("user/shop", &website("plain"))?;
    let changed = owner
        .call(
            Method::PUT,
            &format!("/api/v1/apps/{id}"),
            Some(&json!({
                "repository": "user/shop", "branch": "main", "port": 3000,
                "health_path": "/health", "memory_mb": 256, "cpu_millis": 500
            })),
        )
        .await?;
    assert_eq!(changed.status(), StatusCode::OK);
    owner.deploy_live(&id).await?;
    wait_until_retired(&stack, 1, 0).await?;
    let volumes = docker(&[
        "volume",
        "ls",
        "--quiet",
        "--filter",
        &format!("name={}-volume", stack.instance),
    ])?;
    assert_eq!(volumes.lines().count(), 1, "{volumes}");
    Ok(())
}

fn assert_isolated(stack: &Stack, main: &str, database: &str, worker: &str) -> Result<()> {
    for container in [database, worker] {
        assert_eq!(
            inspect(
                container,
                "{{.HostConfig.CapDrop}} {{.HostConfig.SecurityOpt}} {{.HostConfig.Memory}} {{.HostConfig.Privileged}} {{len .HostConfig.PortBindings}} {{len .HostConfig.Binds}}"
            )?,
            "[ALL] [no-new-privileges] 268435456 false 0 0"
        );
    }
    let proxy = format!("{}-proxy", stack.instance);
    for name in ["db", "shop-db", "worker"] {
        assert!(
            docker(&["exec", &proxy, "getent", "hosts", name]).is_err(),
            "the proxy sees {name}"
        );
    }
    docker(&["exec", &proxy, "getent", "hosts", main])?;
    for name in ["db", "shop-db"] {
        docker(&["exec", worker, "nc", "-z", name, "5432"])?;
    }
    assert_known_by_own_address(database, worker)
}

fn assert_known_by_own_address(database: &str, worker: &str) -> Result<()> {
    let addresses = docker(&["exec", database, "hostname", "-i"])?;
    let own_address = addresses.split_whitespace().next().context("no address")?;
    docker(&[
        "exec",
        "--detach",
        database,
        "nc",
        "-l",
        "-s",
        own_address,
        "-p",
        "5555",
    ])?;
    docker(&[
        "exec",
        worker,
        "sh",
        "-c",
        "for try in 1 2 3 4 5; do nc -z db 5555 && exit; sleep 1; done; exit 1",
    ])?;
    Ok(())
}

async fn wait_until_retired(stack: &Stack, applications: usize, data: usize) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(40);
    while stack.application_containers()?.len() != applications
        || stack.containers("data")?.len() != data
    {
        ensure!(Instant::now() < deadline, "the old version was not removed");
        sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

async fn visit_during<T>(
    stack: &Stack,
    hostname: &str,
    action: impl Future<Output = Result<T>>,
) -> Result<usize> {
    let is_done = Arc::new(AtomicBool::new(false));
    let failures = AtomicUsize::new(0);
    let visits = async {
        while !is_done.load(Ordering::Relaxed) {
            let visit = stack.visit(hostname, "/").await;
            if !visit.is_ok_and(|(status, _)| status == StatusCode::OK) {
                failures.fetch_add(1, Ordering::Relaxed);
            }
        }
    };
    let act = async {
        let result = action.await;
        is_done.store(true, Ordering::Relaxed);
        result
    };
    let ((), result) = tokio::join!(visits, act);
    result?;
    Ok(failures.into_inner())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_main_service_with_a_volume_survives_a_failed_version() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let compose = "services: {site: {build: ., volumes: ['files:/files']}}\nvolumes: {files: }\n";
    let start = |check: &str| {
        website("page").replace(
            "CMD [\"httpd\"",
            &format!("CMD [\"sh\", \"-c\", \"{check}; date +%s%N >> /files/starts; cp /files/starts /www/starts; exec \\\"$@\\\"\", \"sh\", \"httpd\""),
        )
    };
    stack.publish_files(
        "user/shop",
        &[
            ("Dockerfile", &start("true")),
            (
                "deploy/site.yaml",
                &compose.replace("build: .", "build: .."),
            ),
        ],
    )?;
    let application = create(
        &owner,
        &json!({ "compose_file": "deploy/site.yaml", "main_service": "site" }),
    )
    .await?;
    let id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    owner.deploy_live(&id).await?;
    assert_eq!(
        stack.visit(&hostname, "/starts").await?.1.lines().count(),
        1
    );

    stack.publish_files(
        "user/shop",
        &[
            ("Dockerfile", &start("exit 4")),
            (
                "deploy/site.yaml",
                &compose.replace("build: .", "build: .."),
            ),
        ],
    )?;
    let failed = owner.deploy(&id).await?;
    assert_eq!(failed["failure_code"], "application_exited");
    let starts = stack.visit_when_ready(&hostname, "/starts").await?;
    assert_eq!(starts.lines().count(), 2, "{starts}");
    owner.deploy(&id).await?;

    let missing = json!({
        "repository": "user/shop", "branch": "main", "port": 3000, "health_path": "/health",
        "memory_mb": 256, "cpu_millis": 500, "source": "compose"
    });
    owner
        .call(Method::PUT, &format!("/api/v1/apps/{id}"), Some(&missing))
        .await?;
    let failed = owner.deploy(&id).await?;
    assert_eq!(failed["failure_code"], "compose_not_found");
    for path in ["../secret.yml", "/etc/x.yml", "a b.yml", "*.yml"] {
        let mut settings = missing.clone();
        settings["compose_file"] = json!(path);
        let refused = owner
            .call(Method::PUT, &format!("/api/v1/apps/{id}"), Some(&settings))
            .await?;
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY, "{path}");
    }
    Ok(())
}

const OPEN: &str = "
include: [infra/tools.yml]
services:
  web:
    build: .
    ports: ['8080:3000']
    volumes: ['./site:/www/site']
    configs: [{source: page, target: /www/config.txt}]
    secrets: [{source: token, target: /www/token.txt}]
  api:
    image: shop-tools
    build: {context: tools, args: {GREETING: hi}}
    command: httpd -f -p 4000 -h /uploads
    ports: ['4000:4000']
    volumes: ['./uploads:/uploads', './seed:/seed']
  worker: {image: shop-tools, pull_policy: never}
configs: {page: {content: 'token ${TOKEN}'}}
secrets: {token: {environment: TOKEN}}
";
const TOOLS: &str = "
services:
  judge:
    image: shop-tools
    privileged: true
    network_mode: host
    cap_add: [SYS_ADMIN]
    extends: {file: base.yml, service: tool}
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
      - /etc:/server:ro
";

fn publish_open(stack: &Stack, dockerfile: &str, page: &str) -> Result<String> {
    stack.publish_files(
        "user/shop",
        &[
            ("Dockerfile", dockerfile),
            ("tools/Dockerfile", WORKER),
            ("compose.yml", OPEN),
            ("infra/tools.yml", TOOLS),
            (
                "infra/base.yml",
                "services: {tool: {environment: {LEVEL: one}, env_file: level.txt}}",
            ),
            ("infra/level.txt", "MODE='two' # note\n"),
            ("site/page.txt", page),
            ("seed/.gitkeep", ""),
            (".dockerignore", "site\n"),
        ],
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn everything_in_the_file_is_accepted() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    publish_open(&stack, &website("v1"), "first")?;
    let addresses = json!([{ "service": "api", "port": 4000 }]);
    let application = create(&owner, &json!({ "addresses": addresses })).await?;
    let id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    let api = text(&application["links"][0], "hostname")?;
    assert_eq!(api, format!("api.{hostname}"));
    owner
        .call(
            Method::PUT,
            &format!("/api/v1/apps/{id}/environment/TOKEN"),
            Some(&json!({ "value": PASSWORD, "is_secret": true })),
        )
        .await?;

    let first = owner.deploy_live(&id).await?;
    let first_id = text(&first, "id")?;
    let log = owner.logs(&first_id).await?;
    assert!(!log.contains(PASSWORD), "{log}");
    assert_eq!(log.matches("Building ").count(), 2, "{log}");
    let page = |path: &'static str| {
        let (stack, hostname) = (&stack, &hostname);
        async move { Ok::<_, anyhow::Error>(stack.visit(hostname, path).await?.1.trim().to_owned()) }
    };
    assert_eq!(page("/site/page.txt").await?, "first");
    assert_eq!(page("/config.txt").await?, format!("token {PASSWORD}"));
    assert_eq!(page("/token.txt").await?, PASSWORD);

    let main = format!("{}-app-{first_id}", stack.instance);
    let judge = format!("{main}-judge");
    assert_eq!(
        inspect(
            &judge,
            "{{.HostConfig.Privileged}} {{.HostConfig.NetworkMode}} {{.State.Running}}"
        )?,
        "true host true"
    );
    docker(&["exec", &judge, "test", "-S", "/var/run/docker.sock"])?;
    docker(&["exec", &judge, "test", "-f", "/server/passwd"])?;
    let environment = inspect(&judge, "{{.Config.Env}}")?;
    for variable in ["LEVEL=one", "MODE=two"] {
        assert!(environment.contains(variable), "{environment}");
    }
    let states = states(&owner, &id).await?;
    let running = [
        ("web", "running"),
        ("api", "running"),
        ("judge", "running"),
        ("worker", "running"),
    ];
    assert_eq!(states, expected(&running));

    let kept = (StatusCode::OK, "kept".to_owned());
    let uploads = container(&stack, "data", "-api")?;
    docker(&[
        "exec",
        &uploads,
        "sh",
        "-c",
        "echo kept > /uploads/file.txt; echo kept > /seed/file.txt; chown 999 /uploads /seed; chmod 700 /seed",
    ])?;
    assert_eq!(stack.visit(&api, "/file.txt").await?, kept);

    publish_open(&stack, &website("v2"), "second")?;
    let failures = visit_during(&stack, &hostname, owner.deploy_live(&id)).await?;
    assert_eq!(failures, 0);
    assert_eq!(page("/").await?, "v2");
    assert_eq!(page("/site/page.txt").await?, "second");
    assert_eq!(stack.visit(&api, "/file.txt").await?, kept);
    assert_eq!(
        docker(&["exec", &uploads, "stat", "-c", "%u %a", "/uploads", "/seed"])?,
        "999 755\n999 700"
    );

    publish_open(
        &stack,
        "FROM scratch\nADD base.tar /\nCMD [\"sh\", \"-c\", \"exit 3\"]\n",
        "third",
    )?;
    let failed = owner.deploy(&id).await?;
    assert_eq!(failed["failure_code"], "application_exited");
    let deadline = Instant::now() + Duration::from_secs(20);
    while page("/site/page.txt").await? != "second" {
        ensure!(
            Instant::now() < deadline,
            "the live files were not restored"
        );
        sleep(Duration::from_millis(200)).await;
    }

    let restored = owner
        .start_deployment(&format!("/api/v1/deployments/{first_id}/restore"))
        .await?;
    let restored = owner
        .wait_for_status(&restored, &["live", "failed"])
        .await?;
    assert_eq!(restored["status"], "live", "{restored}");
    assert_eq!(page("/site/page.txt").await?, "first");
    assert_eq!(stack.visit(&api, "/file.txt").await?, kept);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_start_continues_after_the_answer() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let cache = "test -f /data/seen && sleep 25; touch /data/seen /tmp/ready; exec sleep 600";
    let compose = json!({
        "services": {
            "web": {
                "build": ".",
                "ports": ["3000"],
                "depends_on": { "cache": { "condition": "service_healthy" } }
            },
            "cache": {
                "build": "tools",
                "command": ["sh", "-c", cache],
                "tmpfs": "/tmp",
                "volumes": ["cache:/data"],
                "healthcheck": {
                    "test": ["CMD", "test", "-f", "/tmp/ready"],
                    "interval": "1s",
                    "retries": 60
                }
            }
        },
        "volumes": { "cache": null }
    });
    stack.publish_files(
        "user/shop",
        &[
            ("Dockerfile", &website("v1")),
            ("tools/Dockerfile", WORKER),
            ("compose.yml", &compose.to_string()),
        ],
    )?;
    let application = create(&owner, &json!({})).await?;
    let id = text(&application, "id")?;
    owner.deploy_live(&id).await?;
    let app = format!("/api/v1/apps/{id}");
    assert_eq!(
        owner.command(&format!("{app}/restart")).await?,
        StatusCode::ACCEPTED
    );
    let hostname = text(&application, "hostname")?;
    assert_eq!(stack.visit_when_ready(&hostname, "/").await?, "v1");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn files_that_cannot_work_stop_before_anything_starts() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = create(&owner, &json!({ "main_service": "web" })).await?;
    let id = text(&application, "id")?;
    for (compose, problem) in [
        (
            "services: {web: {build: ., volumes: ['../../etc:/etc']}}",
            "web.volumes[0]: must be a path inside the repository.",
        ),
        (
            "include: [../other.yml]\nservices: {web: {build: .}}",
            "include: must be a path inside the repository.",
        ),
        (
            "include: [other.yml]\nservices: {web: {build: .}}",
            "other.yml: is not in the repository.",
        ),
        (
            "services: {web: {build: ., secrets: [key]}}\nsecrets: {key: {file: ./key.txt}}",
            "key.txt is not in the repository.",
        ),
    ] {
        publish(&stack, &web("v1"), compose)?;
        let failed = owner.deploy(&id).await?;
        assert_eq!(failed["failure_code"], "compose_rejected", "{failed}");
        let log = owner.logs(&text(&failed, "id")?).await?;
        assert!(log.contains(problem), "{problem}\n{log}");
        for role in ["app", "data", "build"] {
            assert_eq!(stack.containers(role)?.len(), 0);
        }
    }
    let settings = |addresses: Value| {
        json!({
            "repository": "user/shop", "branch": "main", "port": 3000, "health_path": "/health",
            "memory_mb": 256, "cpu_millis": 500, "source": "compose", "addresses": addresses
        })
    };
    let app = format!("/api/v1/apps/{id}");
    for addresses in [
        json!([{ "service": "api", "port": 1 }, { "service": "API", "port": 2 }]),
        json!([{ "service": "api", "port": 0 }]),
        json!([{ "service": "a/b", "port": 1 }]),
    ] {
        let refused = owner
            .call(Method::PUT, &app, Some(&settings(addresses)))
            .await?;
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    let ghost = settings(json!([{ "service": "ghost", "port": 1 }]));
    owner.call(Method::PUT, &app, Some(&ghost)).await?;
    publish(&stack, &web("v1"), "services: {web: {build: .}}")?;
    let failed = owner.deploy(&id).await?;
    assert_eq!(failed["failure_code"], "compose_rejected", "{failed}");
    owner
        .call(Method::PUT, &app, Some(&settings(json!([]))))
        .await?;

    let crashing = compose_file(
        "
services:
  web: {build: ., ports: ['3000'], depends_on: {db: {condition: service_healthy}}}
  db: {image: POSTGRES
, volumes: ['data:/var/lib/postgresql']}
volumes: {data: }
",
    )?;
    publish(&stack, &web("v1"), &crashing)?;
    let failed = owner.deploy(&id).await?;
    assert_eq!(failed["failure_code"], "service_failed", "{failed}");
    let log = owner.logs(&text(&failed, "id")?).await?;
    assert!(log.contains("web waits for db, but db"), "{log}");
    assert_eq!(stack.application_containers()?.len(), 0);
    assert_eq!(stack.containers("data")?.len(), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_deploys_a_stack_in_the_browser() -> Result<()> {
    let stack = Stack::start().await?;
    stack.register().await?;
    publish(&stack, &web("v1"), &shop()?)?;
    stack.publish_files(
        "user/broken",
        &[(
            "compose.yaml",
            "services: {web: {image: busybox, depends_on: [ghost]}}",
        )],
    )?;
    run_browser_test(&stack, "compose", &[]).await
}

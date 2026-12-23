use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use crate::{
    compose::{container, create},
    harness::{Owner, Stack, docker, text, website},
    panel::run_browser_test,
};

const TASK_DEADLINE: Duration = Duration::from_secs(90);
const MARKER: &str = "row-that-must-stay-private";
const APPLICATION: &str = "FROM scratch
ADD base.tar /
RUN mkdir /www && echo ok > /www/health
CMD echo \"$DATABASE_URL\" > /www/url; exec httpd -f -p 3000 -h /www
";

struct Client<'a> {
    stack: &'a Stack,
    application_id: String,
    url: String,
}

impl Client<'_> {
    fn query(&self, sql: &str) -> Result<String> {
        self.query_as(&self.url, sql)
    }

    fn query_as(&self, url: &str, sql: &str) -> Result<String> {
        docker(&[
            "run",
            "--rm",
            "--network",
            &format!("{}-app-{}", self.stack.instance, self.application_id),
            "--env",
            "PGCONNECT_TIMEOUT=3",
            Stack::postgres_image()?,
            "psql",
            "--quiet",
            "--tuples-only",
            "--no-align",
            url,
            "--command",
            sql,
        ])
    }

    fn rejects(&self, url: &str, sql: &str, reason: &str) -> Result<()> {
        let outcome = self.query_as(url, sql);
        let error = outcome.err().with_context(|| format!("{sql} worked"))?;
        ensure!(error.to_string().contains(reason), "{sql}: {error}");
        Ok(())
    }
}

async fn wait_for(
    owner: &Owner<'_>,
    path: &str,
    is_done: impl Fn(&Value) -> bool,
) -> Result<Value> {
    let deadline = Instant::now() + TASK_DEADLINE;
    loop {
        let database = owner.get(path).await?;
        if is_done(&database) {
            return Ok(database);
        }
        ensure!(Instant::now() < deadline, "database is stuck: {database}");
        sleep(Duration::from_millis(200)).await;
    }
}

fn backups<'a>(database: &'a Value, kind: &str) -> Vec<&'a Value> {
    database["backups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|backup| backup["kind"] == kind)
        .collect()
}

fn finished(database: &Value, kind: &str) -> usize {
    backups(database, kind)
        .iter()
        .filter(|backup| backup["size_bytes"].is_u64())
        .count()
}

async fn back_up(owner: &Owner<'_>, path: &str) -> Result<String> {
    let before = finished(&owner.get(path).await?, "manual");
    let request = format!("{path}/backups");
    assert_eq!(owner.command(&request).await?, StatusCode::NO_CONTENT);
    let database = wait_for(owner, path, |found| finished(found, "manual") > before).await?;
    text(backups(&database, "manual")[0], "id")
}

async fn restore(owner: &Owner<'_>, path: &str, backup: &str) -> Result<Value> {
    let request = format!("{path}/backups/{backup}/restore");
    assert_eq!(owner.command(&request).await?, StatusCode::NO_CONTENT);
    wait_for(owner, path, |found| found["state"] == "running").await
}

#[tokio::test(flavor = "multi_thread")]
async fn databases_are_private_and_backups_bring_data_back() -> Result<()> {
    let mut stack = Stack::start().await?;
    let owner = stack.register().await?;
    let web = owner.publish_application(APPLICATION).await?;
    let (web_id, project) = (text(&web, "id")?, text(&web, "project_id")?);
    let api = owner
        .create_application(&project, "api", "user/web")
        .await?;
    let api_id = text(&api, "id")?;
    let other = owner
        .create("/api/v1/projects", &json!({ "name": "blog" }))
        .await?;
    let foreign = owner
        .create_application(&text(&other, "id")?, "web", "user/web")
        .await?;

    let create = format!("/api/v1/projects/{project}/databases");
    let body = json!({ "name": "shop-db" });
    let anonymous = stack.send(Method::POST, &create, &[], Some(&body)).await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let created = owner.create(&create, &body).await?;
    assert_eq!(created["state"], "preparing");
    let path = format!("/api/v1/databases/{}", text(&created, "id")?);
    let connect = format!("{path}/apps/{web_id}");
    let early = owner.call(Method::PUT, &connect, None).await?;
    assert_eq!(early.status(), StatusCode::CONFLICT);
    let repeated = owner.call(Method::POST, &create, Some(&body)).await?;
    assert_eq!(repeated.status(), StatusCode::CONFLICT);
    let database = wait_for(&owner, &path, |found| found["state"] == "running").await?;
    assert!(database["size_bytes"].is_u64());
    assert_eq!(database["applications"].as_array().map(Vec::len), Some(2));

    let connected = owner.call(Method::PUT, &connect, None).await?;
    assert_eq!(connected.status(), StatusCode::NO_CONTENT);
    let repeated = owner.call(Method::PUT, &connect, None).await?;
    assert_eq!(repeated.status(), StatusCode::CONFLICT);
    let foreign = format!("{path}/apps/{}", text(&foreign, "id")?);
    let foreign = owner.call(Method::PUT, &foreign, None).await?;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);

    let environment = format!("/api/v1/apps/{web_id}/environment");
    let variables = owner.get(&environment).await?;
    assert_eq!(variables["variables"][0]["name"], "DATABASE_URL");
    assert_eq!(variables["variables"][0]["value"], Value::Null);
    assert_eq!(variables["variables"][0]["database_name"], "shop-db");
    let variable = format!("{environment}/DATABASE_URL");
    let value = json!({ "value": "postgres://elsewhere", "is_secret": false });
    for (method, body) in [(Method::PUT, Some(&value)), (Method::DELETE, None)] {
        let managed = owner.call(method, &variable, body).await?;
        assert_eq!(managed.status(), StatusCode::CONFLICT);
    }

    owner.deploy_live(&web_id).await?;
    let hostname = text(&web, "hostname")?;
    let url = stack.visit_when_ready(&hostname, "/url").await?;
    let (credentials, server) = url
        .strip_prefix("postgres://")
        .and_then(|rest| rest.split_once('@'))
        .context("no database address")?;
    let password = credentials.strip_prefix("app:").context("no password")?;
    let stored = stack.query("SELECT databases::text FROM databases")?;
    assert!(stored.contains("shop-db") && !stored.contains(password));
    let client = Client {
        stack: &stack,
        application_id: web_id.clone(),
        url: url.clone(),
    };
    client.query(&format!(
        "CREATE EXTENSION citext;
         CREATE TABLE notes (id serial PRIMARY KEY, body citext);
         INSERT INTO notes (body) VALUES ('{MARKER}');
         ALTER TABLE notes ENABLE ROW LEVEL SECURITY;
         ALTER TABLE notes FORCE ROW LEVEL SECURITY;
         CREATE POLICY visible ON notes USING (current_setting('app.seen', true) = 'yes')
             WITH CHECK (true);
         CREATE TABLE payload AS
             SELECT md5(random()::text) AS value FROM generate_series(1, 100000);"
    ))?;
    let checksum = "SELECT md5(string_agg(value, ',' ORDER BY value)) FROM payload";
    let expected = client.query(checksum)?;
    let count = "SET app.seen = 'yes'; SELECT count(*) FROM notes";
    assert_eq!(client.query("SELECT count(*) FROM notes")?, "0");
    assert_eq!(client.query(count)?, "1");

    client.rejects(&url, "COPY notes TO PROGRAM 'id'", "permission denied")?;
    client.rejects(&url, "CREATE ROLE admin SUPERUSER", "permission denied")?;
    client.rejects(&url, "SET ROLE postgres", "permission denied")?;
    client.rejects(
        &url,
        "SELECT pg_read_file('/etc/passwd')",
        "permission denied",
    )?;
    let maintenance = format!(
        "postgres://app:{password}@{}/postgres",
        server.trim_end_matches("/app")
    );
    client.rejects(&maintenance, "SELECT 1", "permission denied")?;
    for role in ["postgres", "backup"] {
        let address = format!("postgres://{role}:{password}@{server}");
        client.rejects(&address, "SELECT 1", "password authentication failed")?;
    }
    let container = server.split(':').next().context("no host")?;
    assert_eq!(docker(&["port", container])?, "");
    docker(&[
        "network",
        "create",
        &format!("{}-app-{api_id}", stack.instance),
    ])?;
    let outsider = Client {
        stack: &stack,
        application_id: api_id.clone(),
        url: url.clone(),
    };
    let address = docker(&[
        "inspect",
        "--format",
        &format!(
            "{{{{(index .NetworkSettings.Networks \"{}-app-{web_id}\").IPAddress}}}}",
            stack.instance
        ),
        container,
    ])?;
    assert!(!address.is_empty());
    outsider.rejects(&url, "SELECT 1", "could not translate host name")?;
    outsider.rejects(&url.replace(container, &address), "SELECT 1", "connection")?;

    let first = back_up(&owner, &path).await?;
    let directory = stack.backup_directory().join(text(&created, "id")?);
    let file = directory.join(format!("{first}.backup"));
    assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(&directory)?.permissions().mode() & 0o777,
        0o700
    );
    let contents = fs::read(&file)?;
    assert!(contents.len() > 1024 * 1024);
    assert!(!contents.windows(5).any(|window| window == b"PGDMP"));

    client.query("INSERT INTO notes (body) VALUES ('second')")?;
    let restored = restore(&owner, &path, &first).await?;
    assert_eq!(restored["is_restore_failed"], false);
    assert_eq!(client.query(count)?, "1");
    assert_eq!(
        client.query("SET app.seen = 'yes'; SELECT body FROM notes")?,
        MARKER
    );
    assert_eq!(client.query(checksum)?, expected);
    let safety = text(backups(&restored, "before_restore")[0], "id")?;
    restore(&owner, &path, &safety).await?;
    assert_eq!(client.query(count)?, "2");

    let mut damaged = contents.clone();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    for broken in [&damaged[..], &contents[..middle]] {
        fs::write(&file, broken)?;
        let failed = restore(&owner, &path, &first).await?;
        assert_eq!(failed["is_restore_failed"], true);
        assert_eq!(client.query(count)?, "2");
    }
    let unknown = format!("{path}/backups/{}/restore", Uuid::new_v4());
    assert_eq!(owner.command(&unknown).await?, StatusCode::NOT_FOUND);

    stack.query("UPDATE databases SET ready_at = now() - INTERVAL '2 days'")?;
    wait_for(&owner, &path, |found| finished(found, "daily") == 1).await?;
    let old = Uuid::new_v4();
    let old_file = directory.join(format!("{old}.backup"));
    fs::write(&old_file, "old")?;
    let database_id = text(&created, "id")?;
    stack.query(&format!(
        "INSERT INTO backups (id, database_id, kind, created_at, finished_at, size_bytes)
         SELECT CASE position WHEN 8 THEN '{old}' ELSE gen_random_uuid() END, '{database_id}',
             'manual', now() - position * INTERVAL '1 day', now(), 3
         FROM generate_series(1, 8) AS position"
    ))?;
    assert_eq!(
        owner.command(&format!("{path}/backups")).await?,
        StatusCode::NO_CONTENT
    );
    let kept = wait_for(&owner, &path, |found| {
        backups(found, "manual").len() == 7 && finished(found, "manual") == 7
    })
    .await?;
    assert_eq!(kept["is_restore_failed"], false);
    assert_eq!(finished(&kept, "daily"), 1);
    assert!(!old_file.exists());

    let cookie = owner.cookie.clone();
    let administer = |sql: &str| {
        docker(&[
            "exec",
            container,
            "psql",
            "--username",
            "postgres",
            "--command",
            sql,
        ])
    };
    administer("ALTER ROLE app CONNECTION LIMIT 0")?;
    docker(&["rm", "--force", container])?;
    stack.crash_server().await?;
    stack.start_server().await?;
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    let client = Client {
        stack: &stack,
        application_id: web_id,
        url: url.clone(),
    };
    assert_eq!(client.query(count)?, "2");
    assert_eq!(stack.visit_when_ready(&hostname, "/url").await?, url);

    let disconnected = owner.call(Method::DELETE, &connect, None).await?;
    assert_eq!(disconnected.status(), StatusCode::NO_CONTENT);
    client.rejects(&url, "SELECT 1", "could not translate host name")?;
    let variables = owner.get(&environment).await?;
    assert_eq!(variables["variables"], json!([]));
    assert_eq!(variables["is_restart_needed"], true);
    let missing = owner.call(Method::DELETE, &connect, None).await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let audit = stack.query("SELECT audit_logs::text FROM audit_logs")?;
    for action in [
        "database.create",
        "database.connect",
        "database.disconnect",
        "backup.restore",
    ] {
        assert!(audit.contains(action), "{action}");
    }
    assert!(!audit.contains(password));
    run_browser_test(&stack, "databases", &[]).await
}

#[tokio::test(flavor = "multi_thread")]
async fn compose_services_use_a_database_from_the_panel() -> Result<()> {
    const QUERY: &str = "exec psql \"$URL\" --tuples-only --no-align --command \"$0\"";
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let image = Stack::postgres_image()?;
    let compose = format!(
        "
services:
  web: {{build: ., ports: ['3000']}}
  worker: {{image: '{image}', entrypoint: [sleep, '3600'], environment: {{URL: '${{DATABASE_URL}}'}}}}
  other: {{image: '{image}', entrypoint: [sleep, '3600']}}
"
    );
    stack.publish_files(
        "user/shop",
        &[("Dockerfile", &website("v1")), ("compose.yml", &compose)],
    )?;
    let application = create(&owner, &json!({ "main_service": "web" })).await?;
    let id = text(&application, "id")?;
    let project = text(&application, "project_id")?;
    let databases = format!("/api/v1/projects/{project}/databases");
    let database = owner
        .create(&databases, &json!({ "name": "shop-db" }))
        .await?;
    let path = format!("/api/v1/databases/{}", text(&database, "id")?);
    wait_for(&owner, &path, |found| found["state"] == "running").await?;
    let connect = format!("{path}/apps/{id}");
    let connected = owner.call(Method::PUT, &connect, None).await?;
    assert_eq!(connected.status(), StatusCode::NO_CONTENT);

    owner.deploy_live(&id).await?;
    let worker = container(&stack, "app", "-worker")?;
    docker(&[
        "exec",
        &worker,
        "sh",
        "-c",
        QUERY,
        &format!("CREATE TABLE notes AS SELECT '{MARKER}' AS body"),
    ])?;
    let environment = docker(&["inspect", "--format", "{{.Config.Env}}", &worker])?;
    let url = environment
        .trim_matches(['[', ']'])
        .split(' ')
        .find_map(|variable| variable.strip_prefix("URL="))
        .context("no database address")?
        .to_owned();
    let other = container(&stack, "app", "-other")?;
    let environment = docker(&["inspect", "--format", "{{.Config.Env}}", &other])?;
    assert!(!environment.contains("postgres://"), "{environment}");
    let refused = docker(&["exec", &other, "psql", &url, "--command", "SELECT 1"]);
    let refused = refused
        .err()
        .context("another service reached the database")?;
    assert!(format!("{refused}").contains("could not translate host name"));

    owner.deploy_live(&id).await?;
    let worker = container(&stack, "app", "-worker")?;
    let kept = docker(&["exec", &worker, "sh", "-c", QUERY, "SELECT body FROM notes"])?;
    assert_eq!(kept, MARKER);
    Ok(())
}

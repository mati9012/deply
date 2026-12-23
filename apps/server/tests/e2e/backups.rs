use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

use anyhow::{Result, ensure};
use reqwest::{Method, StatusCode, header};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use crate::{
    harness::{Owner, Stack, docker, text, website},
    panel::run_browser_test,
};

const TASK_DEADLINE: Duration = Duration::from_secs(90);
const MARKER: &str = "row-that-must-stay-private";
const COMPOSE: &str = "
services:
  web:
    build: .
    ports: ['8080:3000']
    volumes: ['./settings:/www/settings:ro', './notes:/www/notes', '/tmp/deply-e2e-outside:/outside']
    depends_on: {db: {condition: service_healthy}}
  db:
    image: POSTGRES
    environment: {POSTGRES_PASSWORD: example, POSTGRES_USER: app}
    volumes: ['data:/var/lib/postgresql']
    healthcheck: {test: 'pg_isready --host 127.0.0.1 --username app', interval: 1s, retries: 60}
volumes:
  data:
";

struct Shop<'a> {
    stack: &'a Stack,
    owner: &'a Owner<'a>,
    path: String,
    hostname: String,
}

impl Shop<'_> {
    fn database(&self) -> Result<String> {
        let containers = self.stack.containers("data")?;
        let database = containers.iter().find(|name| name.ends_with("-db"));
        database.cloned().ok_or_else(|| anyhow::anyhow!("no db"))
    }

    fn query(&self, sql: &str) -> Result<String> {
        let database = self.database()?;
        docker(&[
            "exec",
            &database,
            "psql",
            "--username",
            "app",
            "--quiet",
            "--tuples-only",
            "--no-align",
            "--command",
            sql,
        ])
    }

    fn write_note(&self, note: &str) -> Result<()> {
        let containers = self.stack.application_containers()?;
        let script = format!("echo {note} > /www/notes/note");
        docker(&["exec", &containers[0], "sh", "-c", &script])?;
        Ok(())
    }

    async fn note(&self) -> Result<String> {
        self.stack
            .visit_when_ready(&self.hostname, "/notes/note")
            .await
    }

    async fn backups(&self) -> Result<Value> {
        self.owner.get(&format!("{}/backups", self.path)).await
    }

    async fn wait(&self, is_done: impl Fn(&Value) -> bool) -> Result<Value> {
        let deadline = Instant::now() + TASK_DEADLINE;
        loop {
            let state = self.backups().await?;
            if is_done(&state) {
                return Ok(state);
            }
            ensure!(Instant::now() < deadline, "the backup is stuck: {state}");
            sleep(Duration::from_millis(200)).await;
        }
    }

    async fn back_up(&self) -> Result<String> {
        let path = format!("{}/backups", self.path);
        ensure!(self.owner.command(&path).await? == StatusCode::NO_CONTENT);
        let state = self
            .wait(|state| !state["backups"][0]["finished_at"].is_null())
            .await?;
        ensure!(state["backups"][0]["size_bytes"].is_u64(), "{state}");
        text(&state["backups"][0], "id")
    }

    async fn restore(&self, backup: &str) -> Result<Value> {
        let path = format!("{}/backups/{backup}/restore", self.path);
        ensure!(self.owner.command(&path).await? == StatusCode::NO_CONTENT);
        self.wait(|state| state["is_restoring"] == false).await
    }
}

fn publish(stack: &Stack, settings: &str) -> Result<()> {
    let compose = COMPOSE.replace("POSTGRES\n", &format!("{}\n", Stack::postgres_image()?));
    stack.publish_files(
        "user/shop",
        &[
            ("Dockerfile", &website(settings)),
            ("docker-compose.yml", &compose),
            ("settings/name", settings),
        ],
    )?;
    Ok(())
}

async fn create(owner: &Owner<'_>) -> Result<Value> {
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let path = format!("/api/v1/projects/{}/apps", text(&project, "id")?);
    let body = json!({
        "name": "web", "repository": "user/shop", "branch": "main", "port": 3000,
        "health_path": "/health", "memory_mb": 256, "cpu_millis": 500, "source": "compose"
    });
    owner.create(&path, &body).await
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[tokio::test(flavor = "multi_thread")]
async fn application_backups_bring_all_data_back() -> Result<()> {
    let mut stack = Stack::start().await?;
    let (cookie, path, hostname, first) = {
        let owner = stack.register().await?;
        publish(&stack, "one")?;
        let application = create(&owner).await?;
        let id = text(&application, "id")?;
        let shop = Shop {
            stack: &stack,
            owner: &owner,
            path: format!("/api/v1/apps/{id}"),
            hostname: text(&application, "hostname")?,
        };
        let request = format!("{}/backups", shop.path);
        assert_eq!(owner.command(&request).await?, StatusCode::CONFLICT);
        assert_eq!(shop.backups().await?["volumes"], json!([]));

        owner.deploy_live(&id).await?;
        let state = shop.backups().await?;
        assert_eq!(state["volumes"], json!(["files", "volumes/data"]));
        assert_eq!(state["skipped"], json!(["/tmp/deply-e2e-outside"]));
        shop.query(&format!(
            "CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('{MARKER}')"
        ))?;
        shop.write_note("first")?;
        let first = shop.back_up().await?;
        assert_eq!(shop.query("SELECT count(*) FROM notes")?, "1");

        let file = stack
            .backup_directory()
            .join(&id)
            .join(format!("{first}.backup"));
        assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
        let sealed = fs::read(&file)?;
        assert!(!contains(&sealed, MARKER) && !contains(&sealed, "volumes/data"));

        let download = format!("{request}/{first}/download");
        let anonymous = stack.send(Method::GET, &download, &[], None).await?;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        let unknown = format!("{request}/{}/download", Uuid::new_v4());
        let unknown = owner.call(Method::GET, &unknown, None).await?;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        let response = owner.call(Method::GET, &download, None).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let disposition = response.headers()[header::CONTENT_DISPOSITION].to_str()?;
        assert!(disposition.starts_with("attachment; filename=\"web-"));
        let length = response.content_length();
        let archive = response.bytes().await?;
        assert_eq!(length, Some(archive.len() as u64));
        assert!(contains(&archive, MARKER) && contains(&archive, "files/notes/note"));

        publish(&stack, "two")?;
        owner.deploy_live(&id).await?;
        sleep(Duration::from_secs(8)).await;
        shop.query("INSERT INTO notes VALUES ('second')")?;
        shop.write_note("second")?;
        let restored = shop.restore(&first).await?;
        assert_eq!(restored["is_restore_failed"], false);
        assert_eq!(restored["backups"][0]["kind"], "before_restore");
        assert_eq!(shop.note().await?, "first");
        assert_eq!(shop.query("SELECT body FROM notes")?, MARKER);
        let settings = stack
            .visit_when_ready(&shop.hostname, "/settings/name")
            .await?;
        assert_eq!(settings, "two");
        let safety = text(&restored["backups"][0], "id")?;
        shop.restore(&safety).await?;
        assert_eq!(shop.note().await?, "second");
        assert_eq!(shop.query("SELECT count(*) FROM notes")?, "2");

        let mut damaged = sealed.clone();
        let middle = damaged.len() / 2;
        damaged[middle] ^= 1;
        fs::write(&file, damaged)?;
        assert_eq!(shop.restore(&first).await?["is_restore_failed"], true);
        assert_eq!(shop.query("SELECT count(*) FROM notes")?, "2");
        let broken = owner.call(Method::GET, &download, None).await?;
        assert!(broken.bytes().await.is_err());
        fs::write(&file, sealed)?;

        stack.query(&format!(
            "UPDATE application_backups SET volumes = '{{files}}' WHERE id = '{first}'"
        ))?;
        assert_eq!(shop.restore(&first).await?["is_restore_failed"], true);
        assert_eq!(shop.note().await?, "second");
        stack.query(&format!(
            "UPDATE application_backups SET volumes = '{{files,volumes/data}}' WHERE id = '{first}'"
        ))?;

        let busy = Uuid::new_v4();
        stack.query(&format!(
            "INSERT INTO application_backups (id, application_id, kind, volumes)
             VALUES ('{busy}', '{id}', 'before_restore', '{{files}}')"
        ))?;
        for command in ["stop", "restart", "backups"] {
            let status = owner.command(&format!("{}/{command}", shop.path)).await?;
            assert_eq!(status, StatusCode::CONFLICT, "{command}");
        }
        stack.query(&format!(
            "DELETE FROM application_backups WHERE id = '{busy}'"
        ))?;
        docker(&["pause", &shop.database()?])?;
        (owner.cookie.clone(), shop.path, shop.hostname, first)
    };

    stack.crash_server().await?;
    stack.query(&format!(
        "DELETE FROM application_restores;
         INSERT INTO application_restores (application_id, backup_id, safety_backup_id)
         SELECT application_id, '{first}', id FROM application_backups
         WHERE kind = 'before_restore' AND size_bytes IS NOT NULL
         ORDER BY created_at DESC LIMIT 1"
    ))?;
    stack.start_server().await?;
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    let shop = Shop {
        stack: &stack,
        owner: &owner,
        path,
        hostname,
    };
    let state = shop.wait(|state| state["is_restoring"] == false).await?;
    assert_eq!(state["is_restore_failed"], false);
    assert_eq!(shop.note().await?, "first");
    assert_eq!(shop.query("SELECT body FROM notes")?, MARKER);

    let audit = stack.query("SELECT audit_logs::text FROM audit_logs")?;
    for action in [
        "application_backup.create",
        "application_backup.restore",
        "backup.download",
    ] {
        assert!(audit.contains(action), "{action}");
    }
    run_browser_test(&stack, "backups", &[]).await
}

use std::time::Duration;

use anyhow::{Result, ensure};
use reqwest::{Method, StatusCode};
use serde_json::json;
use tokio::time::{Instant, sleep};

use crate::{
    compose::create,
    harness::{Owner, Stack, docker, text, website},
};

const DEADLINE: Duration = Duration::from_secs(60);
const COMPOSE: &str = "
services:
  web: {build: ., ports: ['3000'], volumes: ['./notes:/www/notes', 'uploads:/uploads']}
  worker: {build: ., command: [sleep, '3600'], volumes: ['queue:/queue']}
volumes: {uploads: {}, queue: {}}
";

impl Stack {
    fn everything_of(&self, id: &str) -> Result<String> {
        let mut found = String::new();
        for list in [
            ["ps", "--all", "--format", "{{.Names}} {{.Networks}}"].as_slice(),
            &["network", "ls", "--format", "{{.Name}}"],
            &["volume", "ls", "--format", "{{.Name}}"],
        ] {
            for line in docker(list)?.lines() {
                if line.contains(&self.instance) && line.contains(id) {
                    let mut names: Vec<&str> = line.split([' ', ',']).collect();
                    names.sort_unstable();
                    found.push_str(&names.join(" "));
                    found.push('\n');
                }
            }
        }
        Ok(found)
    }
}

async fn delete(owner: &Owner<'_>, path: &str) -> Result<StatusCode> {
    Ok(owner.call(Method::DELETE, path, None).await?.status())
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_application_leaves_nothing_behind() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    stack.publish("user/web", &website("neighbour"))?;
    let blog = owner
        .create("/api/v1/projects", &json!({ "name": "blog" }))
        .await?;
    let neighbour = owner
        .create_application(&text(&blog, "id")?, "web", "user/web")
        .await?;
    owner.deploy_live(&text(&neighbour, "id")?).await?;
    let neighbour_containers = stack.everything_of(&text(&neighbour, "id")?)?;
    stack.publish_files(
        "user/shop",
        &[
            ("Dockerfile", &website("shop")),
            ("compose.yml", COMPOSE),
            ("notes/first", "first"),
        ],
    )?;
    let application = create(&owner, &json!({ "main_service": "web" })).await?;
    let (id, hostname) = (text(&application, "id")?, text(&application, "hostname")?);
    let path = format!("/api/v1/apps/{id}");
    let first = owner.deploy_live(&id).await?;
    let images = || docker(&["images", "--quiet", &format!("{}/*", stack.instance)]);
    assert_eq!(images()?.lines().count(), 2);

    let backups = format!("{path}/backups");
    assert_eq!(owner.command(&backups).await?, StatusCode::NO_CONTENT);
    let deadline = Instant::now() + DEADLINE;
    while owner.get(&backups).await?["backups"][0]["size_bytes"].is_null() {
        ensure!(Instant::now() < deadline, "the backup is stuck");
        sleep(Duration::from_millis(200)).await;
    }
    let files = stack.backup_directory().join(&id);
    assert!(files.exists());
    let remains = stack.everything_of(&id)?;
    for part in ["files", "uploads", "queue"] {
        assert!(remains.contains(part), "{remains}");
    }

    let anonymous = stack.send(Method::DELETE, &path, &[], None).await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let foreign = [
        ("cookie", owner.cookie.as_str()),
        ("origin", "https://evil.example"),
    ];
    let forged = stack.send(Method::DELETE, &path, &foreign, None).await?;
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);
    let second = owner.request_deployment(&id).await?;
    assert_eq!(delete(&owner, &path).await?, StatusCode::CONFLICT);
    owner.wait_for_status(&second, &["live"]).await?;
    assert_eq!(stack.visit(&hostname, "/").await?.1.trim(), "shop");

    let deadline = Instant::now() + DEADLINE;
    loop {
        let status = delete(&owner, &path).await?;
        if status == StatusCode::NOT_FOUND {
            break;
        }
        ensure!(
            matches!(
                status,
                StatusCode::NO_CONTENT | StatusCode::ACCEPTED | StatusCode::CONFLICT
            ),
            "the application was not deleted: {status}"
        );
        ensure!(Instant::now() < deadline, "the deletion is stuck");
        sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(stack.everything_of(&id)?, "");
    assert_eq!(stack.everything_of(&text(&first, "id")?)?, "");
    assert_eq!(stack.everything_of(&second)?, "");
    assert!(!files.exists());
    assert_eq!(stack.visit(&hostname, "/").await?.0, StatusCode::NOT_FOUND);
    let deadline = Instant::now() + DEADLINE;
    while images()?.lines().count() > 1 {
        ensure!(Instant::now() < deadline, "the images were not removed");
        sleep(Duration::from_millis(200)).await;
    }
    let audit =
        stack.query("SELECT resource FROM audit_logs WHERE action = 'application.delete'")?;
    assert_eq!(audit, id);

    let neighbour_id = text(&neighbour, "id")?;
    assert_eq!(stack.everything_of(&neighbour_id)?, neighbour_containers);
    let page = stack
        .visit_when_ready(&text(&neighbour, "hostname")?, "/")
        .await?;
    assert_eq!(page.trim(), "neighbour");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_is_deleted_only_when_nothing_uses_it() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner.publish_application(&website("shop")).await?;
    let application_id = text(&application, "id")?;
    let project = text(&application, "project_id")?;
    let databases = format!("/api/v1/projects/{project}/databases");
    let body = json!({ "name": "shop-db" });
    let id = text(&owner.create(&databases, &body).await?, "id")?;
    let path = format!("/api/v1/databases/{id}");
    let deadline = Instant::now() + DEADLINE;
    while owner.get(&path).await?["state"] != "running" {
        ensure!(Instant::now() < deadline, "the database did not start");
        sleep(Duration::from_millis(200)).await;
    }
    let connection = format!("{path}/apps/{application_id}");
    let connected = owner.call(Method::PUT, &connection, None).await?;
    assert_eq!(connected.status(), StatusCode::NO_CONTENT);
    let anonymous = stack.send(Method::DELETE, &path, &[], None).await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(delete(&owner, &path).await?, StatusCode::CONFLICT);

    let backups = format!("{path}/backups");
    assert_eq!(owner.command(&backups).await?, StatusCode::NO_CONTENT);
    let files = stack.backup_directory().join(&id);
    let deadline = Instant::now() + DEADLINE;
    while owner.get(&path).await?["backups"][0]["size_bytes"].is_null() {
        ensure!(Instant::now() < deadline, "the backup is stuck");
        sleep(Duration::from_millis(200)).await;
    }
    assert!(files.exists() && !stack.everything_of(&id)?.is_empty());

    assert_eq!(
        delete(&owner, &format!("/api/v1/apps/{application_id}")).await?,
        StatusCode::NO_CONTENT
    );
    assert_eq!(stack.query("SELECT name FROM projects")?, "shop");
    stack.query(
        "UPDATE backups SET finished_at = NULL, size_bytes = NULL, kind = 'before_restore'",
    )?;
    assert_eq!(delete(&owner, &path).await?, StatusCode::CONFLICT);
    stack.query("UPDATE backups SET finished_at = now()")?;
    assert_eq!(delete(&owner, &path).await?, StatusCode::NO_CONTENT);
    assert_eq!(delete(&owner, &path).await?, StatusCode::NOT_FOUND);
    assert_eq!(stack.everything_of(&id)?, "");
    assert!(!files.exists());
    assert_eq!(stack.query("SELECT count(*) FROM projects")?, "0");
    let audit = stack.query("SELECT resource FROM audit_logs WHERE action = 'database.delete'")?;
    assert_eq!(audit, id);
    Ok(())
}

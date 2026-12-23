use anyhow::Result;
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::harness::{Stack, text, website};

async fn assert_stable_version_survives(
    broken_dockerfile: &str,
    failure_code: &str,
    expected_log: &str,
) -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    stack.publish("user/web", &website("stable"))?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let application = owner
        .create_application(&text(&project, "id")?, "web", "user/web")
        .await?;
    let application_id = text(&application, "id")?;
    let stable = owner.deploy_live(&application_id).await?;

    stack.publish("user/web", broken_dockerfile)?;
    let failed = owner.deploy(&application_id).await?;
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["failure_code"], failure_code);
    let logs = owner.logs(&text(&failed, "id")?).await?;
    assert!(logs.contains(expected_log), "{logs}");
    assert_eq!(
        stack.visit(&text(&application, "hostname")?, "/").await?,
        (StatusCode::OK, "stable".to_owned())
    );
    let containers = stack.application_containers()?;
    assert_eq!(containers.len(), 1, "{containers:?}");
    let current: Value = owner.get(&format!("/api/v1/apps/{application_id}")).await?;
    assert_eq!(current["live_deployment_id"], stable["id"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_build_keeps_the_stable_version() -> Result<()> {
    let dockerfile =
        website("broken").replace("RUN mkdir", "RUN echo compiling && exit 7 && mkdir");
    assert_stable_version_survives(&dockerfile, "build_failed", "compiling").await
}

#[tokio::test(flavor = "multi_thread")]
async fn crashing_application_keeps_the_stable_version() -> Result<()> {
    let dockerfile = format!(
        "{}CMD [\"sh\", \"-c\", \"echo missing configuration; exit 3\"]\n",
        website("crashing")
    );
    assert_stable_version_survives(
        &dockerfile,
        "application_exited",
        "app | missing configuration",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn unhealthy_application_keeps_the_stable_version() -> Result<()> {
    let dockerfile = website("unhealthy").replace("/www/health", "/www/other");
    assert_stable_version_survives(
        &dockerfile,
        "health_check_failed",
        "answered /health with status 404",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn redirecting_health_check_keeps_the_stable_version() -> Result<()> {
    let dockerfile = website("redirecting").replace("echo ok > /www/health", "mkdir /www/health");
    assert_stable_version_survives(&dockerfile, "health_check_failed", "Waiting for /health").await
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_sources_are_explained() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    stack.publish("user/web", &website("v1"))?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let project_id = text(&project, "id")?;
    let missing = owner
        .create_application(&project_id, "missing", "user/missing")
        .await?;
    let failed = owner.deploy(&text(&missing, "id")?).await?;
    assert_eq!(failed["failure_code"], "repository_not_found");

    let web = owner
        .create_application(&project_id, "web", "user/web")
        .await?;
    stack.query("UPDATE applications SET branch = 'develop' WHERE name = 'web'")?;
    let failed = owner.deploy(&text(&web, "id")?).await?;
    assert_eq!(failed["failure_code"], "branch_not_found");
    Ok(())
}

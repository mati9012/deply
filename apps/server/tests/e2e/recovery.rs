use anyhow::Result;
use reqwest::StatusCode;
use serde_json::json;

use crate::harness::{Owner, Stack, docker, text, website};

#[tokio::test(flavor = "multi_thread")]
async fn server_recovers_after_a_crash() -> Result<()> {
    let mut stack = Stack::start().await?;
    let owner = stack.register().await?;
    let cookie = owner.cookie.clone();
    stack.publish("user/web", &website("v1"))?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let application = owner
        .create_application(&text(&project, "id")?, "web", "user/web")
        .await?;
    let application_id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    let first = owner.deploy_live(&application_id).await?;

    stack.publish(
        "user/web",
        &website("v2").replace("RUN mkdir", "RUN sleep 5 && mkdir"),
    )?;
    let interrupted = owner.request_deployment(&application_id).await?;
    owner.wait_for_status(&interrupted, &["building"]).await?;
    stack.crash_server().await?;
    assert_eq!(
        stack.visit(&hostname, "/").await?,
        (StatusCode::OK, "v1".to_owned())
    );
    let live_container = format!("{}-app-{}", stack.instance, text(&first, "id")?);
    docker(&["rm", "--force", &live_container])?;

    stack.start_server().await?;
    let restored = stack.visit_when_ready(&hostname, "/").await?;
    assert_eq!(restored, "v1");
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    owner.wait_for_status(&interrupted, &["live"]).await?;
    assert_eq!(
        stack.visit(&hostname, "/").await?,
        (StatusCode::OK, "v2".to_owned())
    );
    assert_eq!(
        stack.query("SELECT attempts FROM jobs ORDER BY attempts DESC LIMIT 1")?,
        "2"
    );
    assert!(stack.containers("build")?.is_empty());
    Ok(())
}

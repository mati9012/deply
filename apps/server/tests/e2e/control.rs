use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{Method, StatusCode};
use serde_json::json;
use tokio::time::{Instant, sleep};

use crate::harness::{Owner, Stack, docker, text, website};

const METRICS_DEADLINE: Duration = Duration::from_secs(45);

#[tokio::test(flavor = "multi_thread")]
async fn earlier_versions_are_restored_without_a_build() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner.publish_application(&website("v1")).await?;
    let application_id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    let first = owner.deploy_live(&application_id).await?;
    assert_eq!(first["version"], "v0.1.0");
    assert_eq!(first["commit_message"], "Publish");
    assert_eq!(first["replaces_version"], json!(null));

    let moved = website("v2").replace("3000", "4000");
    stack.publish("user/web", &moved)?;
    let settings = json!({
        "repository": "user/web",
        "branch": "main",
        "port": 4000,
        "health_path": "/health",
        "memory_mb": 256,
        "cpu_millis": 500
    });
    let path = format!("/api/v1/apps/{application_id}");
    let updated = owner.call(Method::PUT, &path, Some(&settings)).await?;
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(owner.command(&format!("{path}/restart")).await?, 204);
    assert_eq!(stack.visit_when_ready(&hostname, "/").await?, "v1");

    let second = owner.deploy_live(&application_id).await?;
    assert_eq!(second["version"], "v0.1.1");
    assert_eq!(second["replaces_version"], "v0.1.0");
    assert_eq!(stack.visit(&hostname, "/").await?.1, "v2");

    let first_id = text(&first, "id")?;
    owner.wait_for_status(&first_id, &["successful"]).await?;
    let restored = owner
        .start_deployment(&format!("/api/v1/deployments/{first_id}/restore"))
        .await?;
    let restored = owner
        .wait_for_status(&restored, &["live", "failed"])
        .await?;
    assert_eq!(restored["status"], "live");
    assert_eq!(restored["version"], "v0.1.0");
    assert_eq!(restored["number"], 3);
    assert_eq!(restored["commit_sha"], first["commit_sha"]);
    assert_eq!(stack.visit(&hostname, "/").await?.1, "v1");
    let restored_id = text(&restored, "id")?;
    let stages = owner
        .get(&format!("/api/v1/deployments/{restored_id}/stages"))
        .await?;
    let stages: Vec<_> = stages
        .as_array()
        .context("no stages")?
        .iter()
        .filter_map(|stage| stage["status"].as_str())
        .collect();
    assert_eq!(
        stages,
        [
            "preparing",
            "starting",
            "health_checking",
            "switching_traffic"
        ]
    );

    let again = format!("/api/v1/deployments/{restored_id}/restore");
    assert_eq!(owner.command(&again).await?, StatusCode::CONFLICT);
    let third = owner.deploy_live(&application_id).await?;
    assert_eq!(third["version"], "v0.1.2");
    Ok(())
}

fn images(stack: &Stack) -> Result<usize> {
    let filter = format!("reference={}/*", stack.instance);
    let images = docker(&["images", "--quiet", "--filter", &filter])?;
    Ok(images.lines().count())
}

#[tokio::test(flavor = "multi_thread")]
async fn old_images_are_removed_and_a_full_disk_stops_builds() -> Result<()> {
    let mut stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner.publish_application(&website("v0")).await?;
    let id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    let mut versions = vec![text(&owner.deploy_live(&id).await?, "id")?];
    stack.publish(
        "user/web",
        "FROM scratch\nADD base.tar /\nCMD [\"false\"]\n",
    )?;
    assert_eq!(owner.deploy(&id).await?["status"], "failed");
    for version in 1..6 {
        stack.publish("user/web", &website(&format!("v{version}")))?;
        versions.push(text(&owner.deploy_live(&id).await?, "id")?);
    }
    let oldest = format!("/api/v1/deployments/{}", versions[0]);
    let deadline = Instant::now() + Duration::from_secs(40);
    while images(&stack)? != 4 {
        ensure!(Instant::now() < deadline, "{} images", images(&stack)?);
        sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(owner.get(&oldest).await?["image_id"], json!(null));
    let restore = format!("{oldest}/restore");
    assert_eq!(owner.command(&restore).await?, StatusCode::CONFLICT);
    let restored = owner
        .start_deployment(&format!("/api/v1/deployments/{}/restore", versions[2]))
        .await?;
    let restored = owner
        .wait_for_status(&restored, &["live", "failed"])
        .await?;
    assert_eq!(restored["status"], "live", "{restored}");
    assert_eq!(stack.visit(&hostname, "/").await?.1, "v2");
    let cookie = owner.cookie.clone();

    let proxy = format!("{}-proxy", stack.instance);
    let replaced = docker(&["commit", &proxy])?;
    let foreign = docker(&["commit", "--message", "foreign", &proxy])?;
    stack.crash_server().await?;
    stack.query(&format!(
        "UPDATE deployments SET compose = '{{\"images\": {{\"db\": \"{replaced}\"}}}}'
         WHERE id = '{}'",
        versions[0]
    ))?;
    stack.minimum_free_bytes = u64::MAX;
    stack.start_server().await?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while docker(&["image", "inspect", &replaced]).is_ok() {
        ensure!(Instant::now() < deadline, "the replaced image is kept");
        sleep(Duration::from_millis(200)).await;
    }
    docker(&["rmi", &foreign])?;
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    let refused = owner.deploy(&id).await?;
    assert_eq!(refused["failure_code"], "disk_full");
    assert_eq!(stack.visit(&hostname, "/").await?.1, "v2");
    assert_eq!(images(&stack)?, 4);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_deployments_leave_nothing_behind() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner.publish_application(&website("stable")).await?;
    let application_id = text(&application, "id")?;
    let stable = owner.deploy_live(&application_id).await?;

    let slow_build = website("slow").replace("RUN mkdir", "RUN sleep 60 && mkdir");
    let never_ready = website("unready").replace("/www/health", "/www/other");
    for (dockerfile, stage) in [(slow_build, "building"), (never_ready, "health_checking")] {
        stack.publish("user/web", &dockerfile)?;
        let id = owner.request_deployment(&application_id).await?;
        owner.wait_for_status(&id, &[stage]).await?;
        let blocked = format!("/api/v1/apps/{application_id}/stop");
        assert_eq!(owner.command(&blocked).await?, StatusCode::CONFLICT);
        let cancel = format!("/api/v1/deployments/{id}/cancel");
        assert_eq!(owner.command(&cancel).await?, StatusCode::ACCEPTED);
        let cancelled = owner.wait_for_status(&id, &["cancelled"]).await?;
        assert_eq!(cancelled["failed_stage"], stage);
        assert_eq!(cancelled["failure_code"], json!(null));
        assert_eq!(owner.command(&cancel).await?, StatusCode::CONFLICT);
        assert!(stack.containers("build")?.is_empty());
        assert_eq!(stack.application_containers()?.len(), 1);
    }
    let hostname = text(&application, "hostname")?;
    assert_eq!(stack.visit(&hostname, "/").await?.1, "stable");
    let live = format!("/api/v1/deployments/{}/cancel", text(&stable, "id")?);
    assert_eq!(owner.command(&live).await?, StatusCode::CONFLICT);
    assert_eq!(
        stack.query("SELECT count(*) FROM audit_logs WHERE action = 'deployment.cancel'")?,
        "2"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn applications_stop_start_and_stay_stopped() -> Result<()> {
    let mut stack = Stack::start().await?;
    let owner = stack.register().await?;
    let cookie = owner.cookie.clone();
    let application = owner.publish_application(&website("v1")).await?;
    let path = format!("/api/v1/apps/{}", text(&application, "id")?);
    let hostname = text(&application, "hostname")?;
    let not_deployed = owner.command(&format!("{path}/restart")).await?;
    assert_eq!(not_deployed, StatusCode::CONFLICT);
    let status = owner.get(&format!("{path}/status")).await?;
    assert_eq!(status["state"], "not_deployed");

    let live = owner.deploy_live(&text(&application, "id")?).await?;
    let container = format!("{}-app-{}", stack.instance, text(&live, "id")?);
    assert_eq!(owner.command(&format!("{path}/stop")).await?, 204);
    let status = owner.get(&format!("{path}/status")).await?;
    assert_eq!(status["state"], "stopped");
    assert_eq!(
        stack.visit(&hostname, "/").await?.0,
        StatusCode::BAD_GATEWAY
    );

    stack.crash_server().await?;
    stack.start_server().await?;
    let running = docker(&["inspect", "--format", "{{.State.Running}}", &container])?;
    assert_eq!(running, "false");
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    assert_eq!(owner.command(&format!("{path}/start")).await?, 204);
    assert_eq!(stack.visit_when_ready(&hostname, "/").await?, "v1");
    let status = owner.get(&format!("{path}/status")).await?;
    assert_eq!(status["state"], "running");
    assert!(status["started_at"].is_string());

    let deadline = Instant::now() + METRICS_DEADLINE;
    let samples = loop {
        let samples = owner.get(&format!("{path}/metrics")).await?;
        if samples[0].is_object() {
            break samples;
        }
        ensure!(Instant::now() < deadline, "no metrics were collected");
        sleep(Duration::from_secs(1)).await;
    };
    assert!(samples[0]["memory_bytes"].as_u64() > Some(0));
    let summary = owner.get("/api/v1/apps").await?;
    assert_eq!(summary[0]["status"]["state"], "running");
    assert_eq!(summary[0]["latest_deployment"]["id"], live["id"]);
    assert!(summary[0]["usage"].is_object());
    let recent = owner.get("/api/v1/deployments").await?;
    assert_eq!(recent[0]["application_name"], "web");
    let server = owner.get("/api/v1/server").await?;
    assert!(server["memory_total_bytes"].as_u64() > Some(0));
    assert!(server["disk_total_bytes"].as_u64() > Some(0));

    docker(&["kill", &container])?;
    let status = owner.get(&format!("{path}/status")).await?;
    assert_eq!(status["state"], "crashed");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn cpu_limits_above_the_server_are_lowered_to_it() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner.publish_application(&website("v1")).await?;
    let application_id = text(&application, "id")?;
    let settings = json!({
        "repository": "user/web",
        "branch": "main",
        "port": 3000,
        "health_path": "/health",
        "memory_mb": 128,
        "cpu_millis": 64000
    });
    let path = format!("/api/v1/apps/{application_id}");
    let updated = owner.call(Method::PUT, &path, Some(&settings)).await?;
    assert_eq!(updated.status(), StatusCode::OK);

    let deployment = owner.deploy_live(&application_id).await?;
    let container = format!("{}-app-{}", stack.instance, text(&deployment, "id")?);
    let cores: i64 = docker(&["info", "--format", "{{.NCPU}}"])?.parse()?;
    let limit: i64 = docker(&[
        "inspect",
        "--format",
        "{{.HostConfig.NanoCpus}}",
        &container,
    ])?
    .parse()?;
    assert_eq!(limit, cores.min(64) * 1_000_000_000);
    Ok(())
}

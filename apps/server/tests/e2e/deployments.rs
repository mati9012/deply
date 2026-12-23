use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};

use crate::harness::{Stack, docker, text, website};

#[tokio::test(flavor = "multi_thread")]
async fn new_versions_replace_old_ones_without_downtime() -> Result<()> {
    let stack = Arc::new(Stack::start().await?);
    let owner = stack.register().await?;
    let first_commit = stack.publish("user/web", &website("v1"))?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let project_id = text(&project, "id")?;
    let application = owner
        .create_application(&project_id, "web", "user/web")
        .await?;
    let application_id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    assert_eq!(hostname, "web.shop.localhost");
    assert_eq!(stack.visit(&hostname, "/").await?.0, StatusCode::NOT_FOUND);

    let first = owner.deploy_live(&application_id).await?;
    assert_eq!(first["commit_sha"], json!(first_commit));
    assert_eq!(first["number"], 1);
    assert_eq!(
        stack.visit(&hostname, "/").await?,
        (StatusCode::OK, "v1".to_owned())
    );

    stack.publish("user/web", &website("v2"))?;
    let is_finished = Arc::new(AtomicBool::new(false));
    let visitor = tokio::spawn({
        let stack = Arc::clone(&stack);
        let is_finished = Arc::clone(&is_finished);
        let hostname = hostname.clone();
        async move {
            let mut responses = Vec::new();
            while !is_finished.load(Ordering::Relaxed) {
                responses.push(stack.visit(&hostname, "/").await);
                sleep(Duration::from_millis(20)).await;
            }
            responses
        }
    });
    let reloads = stack.proxy_reloads()?;
    let second = owner.deploy_live(&application_id).await?;
    sleep(Duration::from_secs(7)).await;
    is_finished.store(true, Ordering::Relaxed);
    let mut versions = Vec::new();
    for response in visitor.await? {
        let (status, version) = response?;
        assert_eq!(status, StatusCode::OK, "a visitor saw an error");
        versions.push(version);
    }
    versions.dedup();
    assert_eq!(versions, ["v1", "v2"]);
    assert!(reloads > 0);
    assert_eq!(
        stack.proxy_reloads()?,
        reloads,
        "a reload drops connections"
    );

    let history = owner
        .get(&format!("/api/v1/apps/{application_id}/deployments"))
        .await?;
    assert_eq!(history[0]["id"], second["id"]);
    assert_eq!(history[0]["status"], "live");
    assert_eq!(history[1]["status"], "successful");
    let containers = stack.application_containers()?;
    assert_eq!(containers.len(), 1, "{containers:?}");
    assert!(containers[0].ends_with(&text(&second, "id")?));
    assert!(stack.containers("build")?.is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_requests_create_one_deployment() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    stack.publish("user/web", &website("v1"))?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let application = owner
        .create_application(&text(&project, "id")?, "web", "user/web")
        .await?;
    let path = format!("/api/v1/apps/{}/deploy", text(&application, "id")?);
    let headers = [
        ("cookie", owner.cookie.as_str()),
        ("idempotency-key", "push-1"),
    ];
    let (first, repeated) = tokio::join!(
        stack.send(Method::POST, &path, &headers, None),
        stack.send(Method::POST, &path, &headers, None),
    );
    let (first, repeated) = (first?, repeated?);
    let mut statuses = [first.status(), repeated.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::ACCEPTED]);
    let first: serde_json::Value = first.json().await?;
    let repeated: serde_json::Value = repeated.json().await?;
    assert_eq!(first["id"], repeated["id"]);

    let parallel = owner.call(Method::POST, &path, None).await?;
    assert_eq!(parallel.status(), StatusCode::CONFLICT);
    let finished = owner
        .wait_for_status(&text(&first, "id")?, &["live"])
        .await?;
    assert_eq!(finished["number"], 1);
    assert_eq!(stack.query("SELECT count(*) FROM deployments")?, "1");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn untrusted_code_stays_isolated() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let proxy = format!("{}-proxy", stack.instance);
    let hostile = website("hostile").replace(
        "RUN mkdir",
        &format!(
            "RUN test ! -e /var/run/docker.sock \
             && ! env | grep -qiE 'database_url|deply' \
             && ! wget -T 2 -q -O - http://{proxy}:2019/config/ \
             && ! wget -T 2 -q -O - http://{proxy}/ \
             && ! mount -t tmpfs none /mnt
RUN mkdir"
        ),
    );
    stack.publish("user/hostile", &hostile)?;
    stack.publish("user/neighbour", &website("neighbour"))?;
    let project = owner
        .create("/api/v1/projects", &json!({ "name": "shop" }))
        .await?;
    let project_id = text(&project, "id")?;
    let mut containers = Vec::new();
    for (name, repository) in [("hostile", "user/hostile"), ("neighbour", "user/neighbour")] {
        let application = owner
            .create_application(&project_id, name, repository)
            .await?;
        let deployment = owner.deploy_live(&text(&application, "id")?).await?;
        containers.push(format!(
            "{}-app-{}",
            stack.instance,
            text(&deployment, "id")?
        ));
    }
    let [hostile, neighbour] = &containers[..] else {
        anyhow::bail!("expected two containers");
    };

    let fetch = |url: String| docker(&["exec", hostile, "wget", "-T", "2", "-q", "-O", "-", &url]);
    assert_eq!(fetch("http://127.0.0.1:3000/health".to_owned())?, "ok");
    assert!(fetch(format!("http://{neighbour}:3000/")).is_err());
    let neighbour_address = docker(&[
        "inspect",
        "--format",
        "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
        neighbour,
    ])?;
    assert!(fetch(format!("http://{neighbour_address}:3000/")).is_err());
    assert!(fetch(format!("http://{proxy}:2019/config/")).is_err());

    let settings: serde_json::Value = serde_json::from_str(&docker(&["inspect", hostile])?)?;
    let host = &settings[0]["HostConfig"];
    assert_eq!(host["Memory"], 128 * 1024 * 1024);
    assert_eq!(host["NanoCpus"], 500_000_000);
    assert_eq!(host["PidsLimit"], 512);
    assert_eq!(host["CapDrop"], json!(["ALL"]));
    assert_eq!(host["SecurityOpt"], json!(["no-new-privileges"]));
    assert_eq!(host["Privileged"], false);
    assert_eq!(host["RestartPolicy"]["Name"], "unless-stopped");
    assert_eq!(settings[0]["Mounts"], json!([]));
    let environment = settings[0]["Config"]["Env"]
        .as_array()
        .context("no environment")?;
    assert!(environment.iter().all(|entry| {
        entry.as_str().is_some_and(|entry| {
            entry.starts_with("PORT=")
                || entry.starts_with("PATH=")
                || entry
                    == format!(
                        "DEPLY_URL=http://hostile.shop.localhost:{}",
                        stack.proxy_port
                    )
        })
    }));
    assert_eq!(docker(&["port", hostile])?, "");
    assert_eq!(
        docker(&["port", &proxy])?,
        format!("80/tcp -> 127.0.0.1:{}", stack.proxy_port)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_deploys_only_applications_that_ask_for_it() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner.publish_application(&website("first")).await?;
    let id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    let repository = text(&application, "repository")?;
    let first = owner.deploy_live(&id).await?;
    let path = format!("/api/v1/apps/{id}/deploy-on-push");
    let deployments = format!("/api/v1/apps/{id}/deployments");
    let count = async || -> Result<usize> {
        let listed = owner.get(&deployments).await?;
        Ok(listed.as_array().context("no list")?.len())
    };
    let quiet = Duration::from_secs(3);

    let origin = stack.url("");
    let refused = stack
        .send(
            Method::PUT,
            &path,
            &[("origin", &origin)],
            Some(&json!({ "is_enabled": true })),
        )
        .await?;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

    stack.publish(&repository, &website("second"))?;
    sleep(quiet).await;
    assert_eq!(count().await?, 1);

    let switch = async |is_enabled: bool| -> Result<()> {
        let body = json!({ "is_enabled": is_enabled });
        let changed = owner.call(Method::PUT, &path, Some(&body)).await?;
        assert_eq!(changed.status(), StatusCode::NO_CONTENT);
        Ok(())
    };
    let latest_live = async |expected: usize| -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(60);
        while count().await? < expected {
            ensure!(Instant::now() < deadline, "the push was not deployed");
            sleep(Duration::from_millis(200)).await;
        }
        let latest = owner.get(&deployments).await?[0].clone();
        owner
            .wait_for_status(&text(&latest, "id")?, &["live", "failed"])
            .await
    };
    switch(true).await?;
    assert_eq!(latest_live(2).await?["status"], "live");
    assert_eq!(stack.visit(&hostname, "/").await?.1, "second");

    let third = stack.publish(&repository, &website("third"))?;
    assert_eq!(latest_live(3).await?["commit_sha"], third.trim());
    assert_eq!(stack.visit(&hostname, "/").await?.1, "third");

    let restore = format!("/api/v1/deployments/{}/restore", text(&first, "id")?);
    let restored = owner.start_deployment(&restore).await?;
    owner.wait_for_status(&restored, &["live"]).await?;
    sleep(quiet).await;
    switch(false).await?;
    switch(true).await?;
    sleep(quiet).await;
    assert_eq!(count().await?, 4);
    assert_eq!(stack.visit(&hostname, "/").await?.1, "first");

    stack.publish(&repository, "FROM scratch\nBROKEN")?;
    assert_eq!(latest_live(5).await?["status"], "failed");
    sleep(quiet).await;
    assert_eq!(count().await?, 5);
    assert_eq!(stack.visit(&hostname, "/").await?.1, "first");

    owner.command(&format!("/api/v1/apps/{id}/stop")).await?;
    stack.publish(&repository, &website("fourth"))?;
    sleep(quiet).await;
    assert_eq!(count().await?, 5);
    owner.command(&format!("/api/v1/apps/{id}/start")).await?;
    assert_eq!(latest_live(6).await?["status"], "live");
    assert_eq!(stack.visit(&hostname, "/").await?.1, "fourth");

    let audited = stack.query(
        "SELECT count(*) FROM audit_logs WHERE action = 'deployment.push' AND user_id IS NULL",
    )?;
    assert_eq!(audited.trim(), "4");
    Ok(())
}

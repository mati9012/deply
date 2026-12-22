use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::{
    events::{Socket, next_event, open},
    harness::{Stack, text},
};

const LINE_DEADLINE: Duration = Duration::from_secs(60);
const SECRET: &str = "s3cret-value-for-tests";

fn talking_website(version: &str) -> String {
    format!(
        "FROM public.ecr.aws/docker/library/busybox:1.37@sha256:5b0da975d434fb4475a57a353c505122dffbe8b066b7414a3a4391e20bc41028
RUN mkdir /www && echo ok > /www/health
CMD echo started {version}; echo token $TOKEN >&2; \
  (while sleep 1; do echo tick {version}; done) & exec httpd -f -p 3000 -h /www
"
    )
}

async fn read_until(socket: &mut Socket, wanted: &str) -> Result<Vec<Value>> {
    let mut entries: Vec<Value> = Vec::new();
    let deadline = Instant::now() + LINE_DEADLINE;
    loop {
        ensure!(Instant::now() < deadline, "no {wanted:?} in {entries:?}");
        let batch = next_event(socket).await?.context("logs ended")?;
        entries.extend(batch.as_array().context("not a batch")?.iter().cloned());
        if entries.iter().any(|entry| entry["message"] == wanted) {
            return Ok(entries);
        }
    }
}

fn messages(entries: &[Value]) -> Vec<&str> {
    entries
        .iter()
        .filter_map(|entry| entry["message"].as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn application_logs_follow_the_live_version_without_secrets() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner.publish_application(&talking_website("v1")).await?;
    let id = text(&application, "id")?;
    let token = json!({ "value": SECRET, "is_secret": true });
    let path = format!("/api/v1/apps/{id}/environment/TOKEN");
    let saved = owner.call(Method::PUT, &path, Some(&token)).await?;
    assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    owner.deploy_live(&id).await?;

    let logs = format!("apps/{id}/logs");
    let origin = stack.url("");
    let cookie = owner.cookie.as_str();
    let unknown = format!("apps/{}/logs", uuid::Uuid::new_v4());
    for (path, headers, expected) in [
        (&logs, vec![("origin", origin.as_str())], 401),
        (&logs, vec![("cookie", cookie)], 403),
        (
            &logs,
            vec![("cookie", cookie), ("origin", "https://evil.example")],
            403,
        ),
        (
            &unknown,
            vec![("cookie", cookie), ("origin", origin.as_str())],
            404,
        ),
    ] {
        let status = open(&stack, path, &headers).await?.err();
        assert_eq!(status, Some(expected), "{headers:?}");
    }

    let mut socket = open(&stack, &logs, &[("cookie", cookie), ("origin", &origin)])
        .await?
        .ok()
        .context("the panel was rejected")?;
    let entries = read_until(&mut socket, "tick v1").await?;
    assert_eq!(entries[0], json!({ "type": "source", "version": "v0.1.0" }));
    assert!(messages(&entries).contains(&"started v1"));
    assert!(messages(&entries).contains(&"token ••••••"));

    let replaced = json!({ "value": "another-secret-value", "is_secret": true });
    owner.call(Method::PUT, &path, Some(&replaced)).await?;
    let mut second = open(&stack, &logs, &[("cookie", cookie), ("origin", &origin)])
        .await?
        .ok()
        .context("the panel was rejected")?;
    let entries = read_until(&mut second, "token ••••••").await?;
    assert!(!json!(entries).to_string().contains(SECRET));
    drop(second);

    let restart = format!("/api/v1/apps/{id}/restart");
    assert_eq!(owner.command(&restart).await?, StatusCode::NO_CONTENT);
    let entries = read_until(&mut socket, "started v1").await?;
    let started = messages(&entries)
        .iter()
        .filter(|message| **message == "started v1")
        .count();
    assert_eq!(started, 1);

    stack.publish("user/web", &talking_website("v2"))?;
    owner.deploy_live(&id).await?;
    let entries = read_until(&mut socket, "started v2").await?;
    assert!(entries.contains(&json!({ "type": "source", "version": "v0.1.1" })));

    let logout = owner
        .call(Method::POST, "/api/v1/auth/logout", None)
        .await?;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    while next_event(&mut socket).await?.is_some() {}
    Ok(())
}

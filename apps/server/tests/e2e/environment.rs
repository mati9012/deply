use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use anyhow::{Context, Result};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::harness::{Owner, Stack, text};

const SECRET: &str = "s3cret-value-for-tests";

fn printing_environment(command: &str) -> String {
    format!(
        "FROM public.ecr.aws/docker/library/busybox:1.37@sha256:5b0da975d434fb4475a57a353c505122dffbe8b066b7414a3a4391e20bc41028
RUN mkdir /www && echo ok > /www/health
CMD {command}
"
    )
}

async fn set(owner: &Owner<'_>, path: &str, value: &str, is_secret: bool) -> Result<StatusCode> {
    let body = json!({ "value": value, "is_secret": is_secret });
    Ok(owner.call(Method::PUT, path, Some(&body)).await?.status())
}

fn variable<'a>(environment: &'a Value, name: &str) -> Result<&'a Value> {
    environment["variables"]
        .as_array()
        .and_then(|variables| variables.iter().find(|variable| variable["name"] == name))
        .with_context(|| format!("{name} is missing in {environment}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn variables_reach_the_application_and_secrets_stay_hidden() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner
        .publish_application(&printing_environment(
            "env > /www/env; exec httpd -f -p 3000 -h /www",
        ))
        .await?;
    let id = text(&application, "id")?;
    let hostname = text(&application, "hostname")?;
    let environment = format!("/api/v1/apps/{id}/environment");
    let token = format!("{environment}/TOKEN");
    let level = format!("{environment}/LOG_LEVEL");

    assert_eq!(set(&owner, &level, "info", false).await?, 204);
    assert_eq!(set(&owner, &token, SECRET, true).await?, 204);
    assert_eq!(owner.get(&environment).await?["is_restart_needed"], false);
    owner.deploy_live(&id).await?;
    let visible = stack.visit_when_ready(&hostname, "/env").await?;
    assert!(visible.contains("LOG_LEVEL=info"));
    assert!(visible.contains(&format!("TOKEN={SECRET}")));
    assert!(visible.contains("PORT=3000"));

    let saved = owner.get(&environment).await?;
    assert_eq!(saved["is_restart_needed"], false);
    assert_eq!(variable(&saved, "LOG_LEVEL")?["value"], "info");
    assert_eq!(variable(&saved, "TOKEN")?["value"], Value::Null);
    assert!(!saved.to_string().contains(SECRET));
    let stored = stack.query(
        "SELECT environment_entries::text, encode(sealed_value, 'escape') FROM environment_entries",
    )?;
    assert!(stored.contains("TOKEN") && !stored.contains(SECRET));
    let audit = stack.query("SELECT audit_logs::text FROM audit_logs")?;
    assert!(audit.contains("environment.set") && !audit.contains(SECRET));

    assert_eq!(set(&owner, &level, "debug", false).await?, 204);
    assert_eq!(
        owner.call(Method::DELETE, &token, None).await?.status(),
        204
    );
    assert_eq!(owner.get(&environment).await?["is_restart_needed"], true);
    let restart = format!("/api/v1/apps/{id}/restart");
    assert_eq!(owner.command(&restart).await?, StatusCode::NO_CONTENT);
    assert_eq!(owner.get(&environment).await?["is_restart_needed"], false);
    let visible = stack.visit_when_ready(&hostname, "/env").await?;
    assert!(visible.contains("LOG_LEVEL=debug") && !visible.contains("TOKEN"));

    let missing = owner.call(Method::DELETE, &token, None).await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    for name in ["PORT", "1A", "A-B", "A%3DB", "A%0AB"] {
        let status = set(&owner, &format!("{environment}/{name}"), "x", false).await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
    }
    for value in ["a\0b".to_owned(), "a".repeat(16385)] {
        let status = set(&owner, &token, &value, true).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for (method, path) in [(Method::GET, &environment), (Method::PUT, &token)] {
        let response = stack.send(method, path, &[], None).await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn leaked_and_moved_secrets_are_not_revealed() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let application = owner
        .publish_application(&printing_environment(
            "echo \"token is $TOKEN\"; env > /www/env; exit 1",
        ))
        .await?;
    let id = text(&application, "id")?;
    let environment = format!("/api/v1/apps/{id}/environment");
    set(&owner, &format!("{environment}/TOKEN"), SECRET, true).await?;
    let deployment = owner.deploy(&id).await?;
    assert_eq!(deployment["failure_code"], "application_exited");
    let logs = owner.logs(&text(&deployment, "id")?).await?;
    assert!(logs.contains("token is ••••••"), "{logs}");
    assert!(!logs.contains(SECRET));

    stack.query("UPDATE environment_entries SET name = 'LOG_LEVEL' WHERE name = 'TOKEN'")?;
    let moved = owner.deploy(&id).await?;
    assert_eq!(moved["failure_code"], "secrets_unreadable");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn server_starts_only_with_its_own_protected_key() -> Result<()> {
    let mut stack = Stack::start().await?;
    let path = stack.secret_key_file();
    let key = fs::read(&path)?;
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    stack.crash_server().await?;

    fs::remove_file(&path)?;
    assert_refused(&mut stack, "is missing").await?;
    assert!(!path.exists());
    write_key(&path, &[7; 32], 0o600)?;
    assert_refused(&mut stack, "does not belong").await?;
    write_key(&path, &key, 0o644)?;
    assert_refused(&mut stack, "chmod 600").await?;
    write_key(&path, &key, 0o600)?;
    stack.start_server().await
}

async fn assert_refused(stack: &mut Stack, reason: &str) -> Result<()> {
    let error = stack
        .start_server()
        .await
        .err()
        .context("the server started")?;
    assert!(error.to_string().contains(reason), "{error}");
    Ok(())
}

fn write_key(path: &Path, key: &[u8], mode: u32) -> Result<()> {
    fs::write(path, key)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

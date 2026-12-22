use anyhow::{Result, ensure};
use deply::{issue_setup_code, serve};
use reqwest::{Method, StatusCode, header};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::harness::{OWNER_EMAIL, OWNER_PASSWORD, Stack, is_rootless, session_cookie};

const REGISTER: &str = "/api/v1/auth/register";
const LOGIN: &str = "/api/v1/auth/login";
const SESSION: &str = "/api/v1/auth/session";
const PROJECTS: &str = "/api/v1/projects";

fn registration(code: &str) -> Value {
    json!({ "setup_code": code, "email": OWNER_EMAIL, "password": OWNER_PASSWORD })
}

fn credentials(password: &str) -> Value {
    json!({ "email": OWNER_EMAIL, "password": password })
}

async fn status(
    stack: &Stack,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<StatusCode> {
    Ok(stack.send(method, path, headers, body).await?.status())
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_account_is_created_once_and_only_with_a_valid_code() -> Result<()> {
    let stack = Stack::start().await?;
    let guessed = registration("0000-0000-0000");
    let exhausted = stack.setup_code().await?;
    for _ in 0..5 {
        let rejected = status(&stack, Method::POST, REGISTER, &[], Some(&guessed)).await?;
        assert_eq!(rejected, StatusCode::FORBIDDEN);
    }
    let too_late = registration(&exhausted);
    let rejected = status(&stack, Method::POST, REGISTER, &[], Some(&too_late)).await?;
    assert_eq!(rejected, StatusCode::FORBIDDEN);

    let expired = registration(&stack.setup_code().await?);
    stack.query("UPDATE setup_codes SET expires_at = now()")?;
    let rejected = status(&stack, Method::POST, REGISTER, &[], Some(&expired)).await?;
    assert_eq!(rejected, StatusCode::FORBIDDEN);

    let owner = stack.register().await?;
    assert_eq!(owner.get(SESSION).await?, json!({ "email": OWNER_EMAIL }));
    let mut output = Vec::new();
    issue_setup_code(stack.config()?, &mut output).await?;
    assert_eq!(
        String::from_utf8(output)?.trim(),
        "This server already has an owner account."
    );
    let second = status(&stack, Method::POST, REGISTER, &[], Some(&guessed)).await?;
    assert_eq!(second, StatusCode::FORBIDDEN);
    assert_eq!(stack.query("SELECT count(*) FROM users")?, "1");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_are_protected_and_revocable() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let wrong = credentials("wrong horse battery staple");
    let rejected = status(&stack, Method::POST, LOGIN, &[], Some(&wrong)).await?;
    assert_eq!(rejected, StatusCode::UNAUTHORIZED);

    let headers = [("cookie", owner.cookie.as_str())];
    let login = stack
        .send(
            Method::POST,
            LOGIN,
            &headers,
            Some(&credentials(OWNER_PASSWORD)),
        )
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let set_cookie = login.headers()[header::SET_COOKIE].to_str()?.to_owned();
    for attribute in ["__Host-", "HttpOnly", "Secure", "SameSite=Strict", "Path=/"] {
        assert!(set_cookie.contains(attribute), "{attribute} is missing");
    }
    assert_eq!(login.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(login.headers()[header::CACHE_CONTROL], "no-store");
    let cookie = session_cookie(&login)?;
    let rotated = status(&stack, Method::GET, SESSION, &headers, None).await?;
    assert_eq!(rotated, StatusCode::UNAUTHORIZED);

    let token = cookie
        .split_once('=')
        .map(|(_, token)| token)
        .unwrap_or_default();
    ensure!(token.len() == 64, "unexpected session token");
    let stored = stack.query("SELECT token_hash FROM sessions")?;
    assert!(!stored.contains(token));
    let password_hash = stack.query("SELECT password_hash FROM users")?;
    assert!(password_hash.starts_with("$argon2id$"));

    let headers = [("cookie", cookie.as_str())];
    stack.query("UPDATE sessions SET last_seen_at = now() - interval '25 hours'")?;
    let idle = status(&stack, Method::GET, SESSION, &headers, None).await?;
    assert_eq!(idle, StatusCode::UNAUTHORIZED);
    stack.query("UPDATE sessions SET last_seen_at = now()")?;
    let logout = status(&stack, Method::POST, "/api/v1/auth/logout", &headers, None).await?;
    assert_eq!(logout, StatusCode::NO_CONTENT);
    let revoked = status(&stack, Method::GET, SESSION, &headers, None).await?;
    assert_eq!(revoked, StatusCode::UNAUTHORIZED);

    let audit = stack.query("SELECT action || ' ' || result FROM audit_logs ORDER BY id")?;
    assert_eq!(
        audit.lines().collect::<Vec<_>>(),
        [
            "auth.register success",
            "auth.login failure",
            "auth.login success",
            "auth.logout success"
        ]
    );

    let mut statuses = Vec::new();
    for _ in 0..10 {
        statuses.push(status(&stack, Method::POST, LOGIN, &[], Some(&wrong)).await?);
    }
    assert_eq!(statuses.last(), Some(&StatusCode::TOO_MANY_REQUESTS));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_are_rejected_at_the_boundary() -> Result<()> {
    let stack = Stack::start().await?;
    let id = Uuid::new_v4();
    for (method, path) in [
        (Method::GET, SESSION.to_owned()),
        (Method::POST, "/api/v1/auth/logout".to_owned()),
        (Method::GET, PROJECTS.to_owned()),
        (Method::POST, PROJECTS.to_owned()),
        (Method::GET, format!("/api/v1/projects/{id}/apps")),
        (Method::POST, format!("/api/v1/projects/{id}/apps")),
        (Method::GET, format!("/api/v1/apps/{id}")),
        (Method::POST, format!("/api/v1/apps/{id}/deploy")),
        (Method::GET, format!("/api/v1/apps/{id}/deployments")),
        (Method::GET, format!("/api/v1/deployments/{id}")),
        (Method::GET, format!("/api/v1/deployments/{id}/logs")),
    ] {
        let forged = [("cookie", "__Host-deply_session=forged")];
        for headers in [&forged[..0], &forged[..]] {
            let rejected = status(&stack, method.clone(), &path, headers, None).await?;
            assert_eq!(rejected, StatusCode::UNAUTHORIZED, "{method} {path}");
        }
    }

    let owner = stack.register().await?;
    let cookie = ("cookie", owner.cookie.as_str());
    let project = json!({ "name": "shop" });
    for foreign in [
        ("host", "evil.example"),
        ("origin", "http://evil.example"),
        ("origin", "null"),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
    ] {
        let headers = [cookie, foreign];
        let rejected = status(&stack, Method::POST, PROJECTS, &headers, Some(&project)).await?;
        assert_eq!(rejected, StatusCode::FORBIDDEN, "{foreign:?}");
    }
    let rebound = [cookie, ("host", "evil.example")];
    let rejected = status(&stack, Method::GET, PROJECTS, &rebound, None).await?;
    assert_eq!(rejected, StatusCode::FORBIDDEN);

    let form = [cookie, ("content-type", "text/plain")];
    let rejected = status(&stack, Method::POST, PROJECTS, &form, None).await?;
    assert_eq!(rejected, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let oversized = json!({ "name": "a".repeat(70_000) });
    let rejected = owner.call(Method::POST, PROJECTS, Some(&oversized)).await?;
    assert_eq!(rejected.status(), StatusCode::PAYLOAD_TOO_LARGE);
    for invalid in [
        json!({ "name": "../etc" }),
        json!({ "name": "Shop" }),
        json!({ "name": "shop", "role": "admin" }),
    ] {
        let rejected = owner.call(Method::POST, PROJECTS, Some(&invalid)).await?;
        assert_eq!(rejected.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    let created = owner.create(PROJECTS, &project).await?;
    let duplicate = owner.call(Method::POST, PROJECTS, Some(&project)).await?;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    let applications = format!(
        "{PROJECTS}/{}/apps",
        created["id"].as_str().unwrap_or_default()
    );
    for (field, value) in [
        ("repository", json!("https://internal.example/repo")),
        ("repository", json!("user/repo#main:/etc")),
        ("branch", json!("--upload-pack=sh")),
        ("health_path", json!("//evil.example")),
        ("health_path", json!("/ok\r\nHost: evil")),
        ("port", json!(0)),
        ("memory_mb", json!(1)),
        ("cpu_millis", json!(1_000_000)),
    ] {
        let mut application = json!({
            "name": "web",
            "repository": "user/web",
            "branch": "main",
            "port": 3000,
            "health_path": "/health"
        });
        application[field] = value;
        let rejected = owner
            .call(Method::POST, &applications, Some(&application))
            .await?;
        assert_eq!(
            rejected.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{application}"
        );
    }
    assert_eq!(stack.query("SELECT count(*) FROM applications")?, "0");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn unsafe_server_configurations_do_not_start() -> Result<()> {
    let stack = Stack::start().await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let second = serve(stack.config()?, listener, std::future::pending()).await;
    assert!(second.is_err_and(|error| error.to_string().contains("another Deply server")));

    if !is_rootless()? {
        let mut stack = stack;
        stack.crash_server().await?;
        let mut config = stack.config()?;
        config.runtime.allows_rootful_docker = false;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let rootful = serve(config, listener, std::future::pending()).await;
        assert!(rootful.is_err_and(|error| error.to_string().contains("rootless")));
    }
    Ok(())
}

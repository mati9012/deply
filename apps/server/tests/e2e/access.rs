use std::{
    fmt::Write,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use deply::{issue_setup_code, reset_password, reset_two_factor, serve};
use reqwest::{Method, StatusCode, header};
use ring::hmac;
use serde_json::{Value, json};
use tokio::{net::TcpListener, time::sleep};
use uuid::Uuid;

use crate::harness::{
    OWNER_EMAIL, OWNER_PASSWORD, Owner, Stack, is_rootless, session_cookie, text,
};

const REGISTER: &str = "/api/v1/auth/register";
pub const LOGIN: &str = "/api/v1/auth/login";
const PASSWORD: &str = "/api/v1/auth/password";
pub const SESSION: &str = "/api/v1/auth/session";
const PROJECTS: &str = "/api/v1/projects";
pub const TWO_FACTOR: &str = "/api/v1/auth/two-factor";
pub const CONFIRM: &str = "/api/v1/auth/two-factor/confirm";
pub const DISABLE: &str = "/api/v1/auth/two-factor/disable";
pub const WRONG_PASSWORD: &str = "wrong horse battery staple";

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
    assert_eq!(
        owner.get(SESSION).await?,
        json!({ "email": OWNER_EMAIL, "has_two_factor": false, "is_owner": true })
    );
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

pub fn code_after(secret: &str, steps: u64) -> Result<String> {
    let mut bits = String::new();
    for character in secret.chars() {
        let value = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
            .find(character)
            .context("not base32")?;
        write!(bits, "{value:05b}")?;
    }
    let key: Vec<u8> = (0..bits.len() / 8)
        .map(|index| u8::from_str_radix(&bits[index * 8..index * 8 + 8], 2))
        .collect::<Result<_, _>>()?;
    let step = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() / 30 + steps;
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
    let digest = hmac::sign(&key, &step.to_be_bytes());
    let digest = digest.as_ref();
    let offset = usize::from(digest[19] & 15);
    let number = u32::from_be_bytes(digest[offset..offset + 4].try_into()?) & 0x7fff_ffff;
    Ok(format!("{:06}", number % 1_000_000))
}

pub async fn error(
    stack: &Stack,
    path: &str,
    cookie: Option<&str>,
    body: &Value,
) -> Result<String> {
    let origin = stack.url("");
    let mut headers = vec![("origin", origin.as_str())];
    headers.extend(cookie.map(|cookie| ("cookie", cookie)));
    let response = stack.send(Method::POST, path, &headers, Some(body)).await?;
    if response.status().is_success() {
        return Ok(String::new());
    }
    let body: Value = response.json().await?;
    text(&body["error"], "code")
}

pub fn with_code(password: &str, code: &str) -> Value {
    json!({ "email": OWNER_EMAIL, "password": password, "code": code })
}

pub async fn enable_two_factor(owner: &Owner<'_>) -> Result<String> {
    let stack = owner.stack;
    let cookie = Some(owner.cookie.as_str());
    let password = json!({ "password": OWNER_PASSWORD });
    let wrong = json!({ "password": WRONG_PASSWORD });
    assert_eq!(
        error(stack, TWO_FACTOR, None, &password).await?,
        "unauthenticated"
    );
    assert_eq!(
        error(stack, TWO_FACTOR, cookie, &wrong).await?,
        "wrong_password"
    );
    let login = credentials(OWNER_PASSWORD);
    let other = stack.send(Method::POST, LOGIN, &[], Some(&login)).await?;
    let other = session_cookie(&other)?;

    let enrollment = owner.create(TWO_FACTOR, &password).await?;
    let secret = text(&enrollment, "secret")?;
    assert!(text(&enrollment, "qr_path")?.starts_with('M'));
    let guess = json!({ "code": "00000" });
    assert_eq!(
        error(stack, CONFIRM, cookie, &guess).await?,
        "invalid_second_factor"
    );
    assert_eq!(error(stack, LOGIN, None, &login).await?, "");

    let code = json!({ "code": code_after(&secret, 0)? });
    assert_eq!(error(stack, CONFIRM, cookie, &code).await?, "");
    assert_eq!(owner.get(SESSION).await?["has_two_factor"], true);
    let signed_out = status(stack, Method::GET, SESSION, &[("cookie", &other)], None).await?;
    assert_eq!(signed_out, StatusCode::UNAUTHORIZED);
    assert_eq!(
        error(stack, TWO_FACTOR, cookie, &password).await?,
        "already_exists"
    );
    let stored = stack.query("SELECT encode(sealed_two_factor_secret, 'escape') FROM users")?;
    assert!(!stored.is_empty() && !stored.contains(&secret));
    Ok(secret)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stolen_password_is_not_enough_with_two_factor_login() -> Result<()> {
    let mut stack = Stack::start().await?;
    let (cookie, secret) = {
        let owner = stack.register().await?;
        let secret = enable_two_factor(&owner).await?;
        (owner.cookie.clone(), secret)
    };
    stack.crash_server().await?;
    stack.start_server().await?;

    let only_password = credentials(OWNER_PASSWORD);
    assert_eq!(
        error(&stack, LOGIN, None, &only_password).await?,
        "second_factor_required"
    );
    let next = code_after(&secret, 1)?;
    assert_eq!(
        error(&stack, LOGIN, None, &with_code(WRONG_PASSWORD, &next)).await?,
        "invalid_credentials"
    );
    let valid = with_code(OWNER_PASSWORD, &next);
    assert_eq!(error(&stack, LOGIN, None, &valid).await?, "");
    assert_eq!(
        error(&stack, LOGIN, None, &valid).await?,
        "invalid_second_factor"
    );
    let removal = json!({ "password": OWNER_PASSWORD, "code": next });
    assert_eq!(
        error(&stack, DISABLE, Some(&cookie), &removal).await?,
        "invalid_second_factor"
    );
    stack.crash_server().await?;
    stack.start_server().await?;

    let wrong = with_code(OWNER_PASSWORD, "00000");
    for _ in 0..10 {
        assert_eq!(
            error(&stack, LOGIN, None, &wrong).await?,
            "invalid_second_factor"
        );
    }
    assert_eq!(
        error(&stack, LOGIN, None, &wrong).await?,
        "too_many_attempts"
    );
    sleep(Duration::from_secs(61)).await;
    assert_eq!(
        error(&stack, LOGIN, None, &valid).await?,
        "too_many_second_factors"
    );

    reset_two_factor(stack.config()?, &mut Vec::new()).await?;
    let signed_out = status(&stack, Method::GET, SESSION, &[("cookie", &cookie)], None).await?;
    assert_eq!(signed_out, StatusCode::UNAUTHORIZED);
    assert_eq!(error(&stack, LOGIN, None, &only_password).await?, "");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_password_signs_everyone_else_out() -> Result<()> {
    const NEW_PASSWORD: &str = "an even better horse staple";
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let change = |current: &str, new: &str| json!({ "password": current, "new_password": new });
    let put = async |cookie: &str, body: Value| -> Result<StatusCode> {
        let headers = [("cookie", cookie)];
        status(&stack, Method::PUT, PASSWORD, &headers, Some(&body)).await
    };
    let login = credentials(OWNER_PASSWORD);
    let other = stack.send(Method::POST, LOGIN, &[], Some(&login)).await?;
    let other = session_cookie(&other)?;

    let valid = change(OWNER_PASSWORD, NEW_PASSWORD);
    assert_eq!(put("", valid.clone()).await?, StatusCode::UNAUTHORIZED);
    let guess = change(WRONG_PASSWORD, NEW_PASSWORD);
    assert_eq!(put(&other, guess).await?, StatusCode::FORBIDDEN);
    let short = change(OWNER_PASSWORD, "short");
    assert_eq!(
        put(&owner.cookie, short).await?,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(put(&owner.cookie, valid).await?, StatusCode::NO_CONTENT);
    let session = async |cookie: &str| {
        status(&stack, Method::GET, SESSION, &[("cookie", cookie)], None).await
    };
    assert_eq!(session(&owner.cookie).await?, StatusCode::OK);
    assert_eq!(session(&other).await?, StatusCode::UNAUTHORIZED);
    assert_eq!(
        error(&stack, LOGIN, None, &login).await?,
        "invalid_credentials"
    );
    assert_eq!(
        error(&stack, LOGIN, None, &credentials(NEW_PASSWORD)).await?,
        ""
    );

    let mut output = Vec::new();
    reset_password(stack.config()?, &mut output).await?;
    assert_eq!(session(&owner.cookie).await?, StatusCode::UNAUTHORIZED);
    let output = String::from_utf8(output)?;
    assert!(output.contains(OWNER_EMAIL));
    let issued = output.lines().last().context("no password")?;
    let old = credentials(NEW_PASSWORD);
    assert_eq!(
        error(&stack, LOGIN, None, &old).await?,
        "invalid_credentials"
    );
    assert_eq!(error(&stack, LOGIN, None, &credentials(issued)).await?, "");
    let audit = stack.query("SELECT audit_logs::text FROM audit_logs")?;
    assert!(audit.contains("auth.password_reset"));
    assert!(!audit.contains(issued) && !audit.contains(NEW_PASSWORD));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stolen_session_and_password_cannot_change_the_password() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    let password = json!({ "password": OWNER_PASSWORD });
    let secret = text(&owner.create(TWO_FACTOR, &password).await?, "secret")?;
    let code = json!({ "code": code_after(&secret, 0)? });
    assert_eq!(
        owner
            .call(Method::POST, CONFIRM, Some(&code))
            .await?
            .status(),
        StatusCode::NO_CONTENT
    );
    let change = async |code: Option<&str>| -> Result<StatusCode> {
        let body = json!({
            "password": OWNER_PASSWORD, "new_password": "an even better horse staple", "code": code
        });
        Ok(owner
            .call(Method::PUT, PASSWORD, Some(&body))
            .await?
            .status())
    };
    assert_eq!(change(None).await?, StatusCode::UNAUTHORIZED);
    assert_eq!(change(Some("00000")).await?, StatusCode::FORBIDDEN);
    let code = code_after(&secret, 1)?;
    assert_eq!(change(Some(&code)).await?, StatusCode::NO_CONTENT);
    Ok(())
}

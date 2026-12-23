use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, ensure};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    routing::{delete, get, post},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use reqwest::Method;
use ring::signature::{KeyPair, RSA_PKCS1_2048_8192_SHA256, RsaKeyPair, UnparsedPublicKey};
use rustls_pki_types::{PrivatePkcs1KeyDer, pem::PemObject};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;

use crate::{
    harness::{Owner, Stack, docker, text, website},
    panel::run_browser_test,
};

const APP_ID: i64 = 1234;
const INSTALLATION_ID: i64 = 77;
const REGISTRATION_CODE: &str = "registration-code";
pub const PRIVATE_REPOSITORY: &str = "private/web";
const OTHER_REPOSITORIES: usize = 100;

type Answer = Result<(StatusCode, Json<Value>), StatusCode>;

#[derive(Default)]
struct Records {
    private_key: String,
    tokens: HashMap<String, Value>,
    revoked: usize,
}

#[derive(Clone)]
struct Fixture {
    git_container: String,
    records: Arc<Mutex<Records>>,
}

pub struct FakeGitHub {
    address: SocketAddr,
    fixture: Fixture,
    server: JoinHandle<()>,
}

impl FakeGitHub {
    pub async fn start(git_container: String) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let fixture = Fixture {
            git_container,
            records: Arc::default(),
        };
        let router = Router::new()
            .route("/app-manifests/{code}/conversions", post(convert))
            .route("/app/installations", get(installations))
            .route("/app/installations/{id}/access_tokens", post(create_token))
            .route("/installation/token", delete(revoke_token))
            .route("/installation/repositories", get(repositories))
            .route("/repos/{owner}/{name}/installation", get(installation))
            .route("/repos/{owner}/{name}/commits/{commit}", get(commit))
            .with_state(fixture.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.ok();
        });
        Ok(Self {
            address,
            fixture,
            server,
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    fn tokens(&self) -> Vec<Value> {
        self.fixture
            .read(|records| records.tokens.values().cloned().collect())
    }

    fn revoked(&self) -> usize {
        self.fixture.read(|records| records.revoked)
    }
}

impl Drop for FakeGitHub {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    fn read<T>(&self, action: impl FnOnce(&mut Records) -> T) -> T {
        action(&mut self.records.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn require_app(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        let key = self.read(|records| records.private_key.clone());
        verify(&key, bearer(headers)?).map_err(|_| StatusCode::UNAUTHORIZED)
    }

    fn require_token(&self, headers: &HeaderMap) -> Result<Value, StatusCode> {
        let token = bearer(headers)?;
        self.read(|records| records.tokens.get(token).cloned())
            .ok_or(StatusCode::UNAUTHORIZED)
    }
}

fn bearer(headers: &HeaderMap) -> Result<&str, StatusCode> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)
}

fn verify(private_key: &str, signature: &str) -> Result<()> {
    let encoded = PrivatePkcs1KeyDer::from_pem_slice(private_key.as_bytes())
        .map_err(|_| anyhow!("no private key"))?;
    let pair = RsaKeyPair::from_der(encoded.secret_pkcs1_der()).map_err(|_| anyhow!("bad key"))?;
    let (message, signed) = signature.rsplit_once('.').context("no signature")?;
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, pair.public_key())
        .verify(message.as_bytes(), &BASE64_URL_SAFE_NO_PAD.decode(signed)?)
        .map_err(|_| anyhow!("wrong signature"))?;
    let claims = message.split_once('.').context("no claims")?.1;
    let claims: Value = serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(claims)?)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let expires = claims["exp"].as_u64().context("no expiry")?;
    ensure!(
        claims["iss"].as_str() == Some(&APP_ID.to_string()),
        "wrong issuer"
    );
    ensure!((now..=now + 600).contains(&expires), "wrong expiry");
    Ok(())
}

async fn convert(State(fixture): State<Fixture>, Path(code): Path<String>) -> Answer {
    if code != REGISTRATION_CODE {
        return Err(StatusCode::NOT_FOUND);
    }
    let key = docker(&[
        "exec",
        &fixture.git_container,
        "openssl",
        "genrsa",
        "-traditional",
        "2048",
    ])
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    fixture.read(|records| records.private_key.clone_from(&key));
    let app = json!({
        "id": APP_ID,
        "slug": "deply-test",
        "owner": { "login": "private" },
        "client_secret": "unused-client-secret",
        "webhook_secret": null,
        "pem": key
    });
    Ok((StatusCode::CREATED, Json(app)))
}

async fn installations(State(fixture): State<Fixture>, headers: HeaderMap) -> Answer {
    fixture.require_app(&headers)?;
    let found = json!([
        { "id": 1, "suspended_at": "2026-01-01T00:00:00Z" },
        { "id": INSTALLATION_ID, "suspended_at": null }
    ]);
    Ok((StatusCode::OK, Json(found)))
}

async fn installation(
    State(fixture): State<Fixture>,
    Path((owner, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> Answer {
    fixture.require_app(&headers)?;
    if format!("{owner}/{name}") != PRIVATE_REPOSITORY {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok((StatusCode::OK, Json(json!({ "id": INSTALLATION_ID }))))
}

async fn create_token(
    State(fixture): State<Fixture>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Json(scope): Json<Value>,
) -> Answer {
    fixture.require_app(&headers)?;
    if id != INSTALLATION_ID {
        return Err(StatusCode::FORBIDDEN);
    }
    let token = format!("ghs_{}", Uuid::new_v4().simple());
    if let Some(name) = scope["repositories"][0].as_str() {
        let command = format!("printf %s private/{name} > /srv/tokens/{token}");
        docker(&["exec", &fixture.git_container, "sh", "-c", &command])
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    fixture.read(|records| records.tokens.insert(token.clone(), scope));
    Ok((StatusCode::CREATED, Json(json!({ "token": token }))))
}

async fn revoke_token(State(fixture): State<Fixture>, headers: HeaderMap) -> StatusCode {
    if fixture.require_token(&headers).is_err() {
        return StatusCode::UNAUTHORIZED;
    }
    if let Ok(token) = bearer(&headers) {
        let file = format!("/srv/tokens/{token}");
        docker(&["exec", &fixture.git_container, "rm", "-f", &file]).ok();
        fixture.read(|records| records.revoked += 1);
    }
    StatusCode::NO_CONTENT
}

async fn repositories(
    State(fixture): State<Fixture>,
    Query(query): Query<HashMap<String, usize>>,
    headers: HeaderMap,
) -> Answer {
    fixture.require_token(&headers)?;
    let describe = |name: String, private: bool| json!({ "full_name": name, "private": private, "default_branch": "main" });
    let mut all: Vec<Value> = (1..=OTHER_REPOSITORIES)
        .map(|number| describe(format!("private/public-{number}"), false))
        .collect();
    all.push(describe(PRIVATE_REPOSITORY.to_owned(), true));
    let (size, page) = (query["per_page"], query["page"]);
    let found: Vec<&Value> = all.iter().skip(size * (page - 1)).take(size).collect();
    let body = json!({ "total_count": all.len(), "repositories": found });
    Ok((StatusCode::OK, Json(body)))
}

async fn commit(
    State(fixture): State<Fixture>,
    Path((owner, name, commit)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Answer {
    if owner == "private" {
        fixture
            .require_token(&headers)
            .map_err(|_| StatusCode::NOT_FOUND)?;
    }
    let subject = docker(&[
        "exec",
        &fixture.git_container,
        "git",
        "-C",
        &format!("/srv/git/{owner}/{name}.git"),
        "log",
        "-1",
        "--format=%s",
        &commit,
    ])
    .map_err(|_| StatusCode::NOT_FOUND)?;
    let body = json!({ "commit": { "message": subject } });
    Ok((StatusCode::OK, Json(body)))
}

pub async fn connect(owner: &Owner<'_>) -> Result<Value> {
    let registration = owner
        .call(Method::POST, "/api/v1/github/registration", None)
        .await?;
    ensure!(registration.status() == StatusCode::OK, "no registration");
    let registration: Value = registration.json().await?;
    let url = text(&registration, "url")?;
    let state = url.split_once("?state=").context("no state")?.1;
    owner
        .create(
            "/api/v1/github",
            &json!({ "code": REGISTRATION_CODE, "state": state }),
        )
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn private_repositories_need_a_connection_and_get_a_short_lived_token() -> Result<()> {
    let mut stack = Stack::start().await?;
    let cookie = {
        let owner = stack.register().await?;
        let origin = stack.git_origin();
        let host = origin.split('/').nth(2).context("no host")?;
        let leak = format!(
            "RUN --mount=type=secret,id=GIT_AUTH_TOKEN.{host},target=/token echo leak $(cat /token)"
        );
        stack.publish(
            PRIVATE_REPOSITORY,
            &format!("{}\n{leak}", website("private")),
        )?;
        let project = owner
            .create("/api/v1/projects", &json!({ "name": "demo" }))
            .await?;
        let application = owner
            .create_application(&text(&project, "id")?, "web", PRIVATE_REPOSITORY)
            .await?;
        let application_id = text(&application, "id")?;

        let refused = owner.deploy(&application_id).await?;
        assert_eq!(refused["failure_code"], "repository_not_found");

        let connection = connect(&owner).await?;
        assert_eq!(connection["owner"], "private");
        assert!(!connection.to_string().contains("PRIVATE KEY"));
        let listed = owner.get("/api/v1/github/repositories").await?;
        let listed = listed.as_array().context("no list")?;
        assert_eq!(listed.len(), OTHER_REPOSITORIES + 1);
        assert_eq!(
            listed.last(),
            Some(&json!({
                "name": PRIVATE_REPOSITORY,
                "is_private": true,
                "default_branch": "main"
            }))
        );

        let deployment = owner.deploy_live(&application_id).await?;
        assert_eq!(deployment["commit_message"], "Publish");
        assert_eq!(
            stack.visit(&text(&application, "hostname")?, "/").await?.1,
            "private"
        );
        let tokens = stack.github.tokens();
        assert_eq!(tokens.len(), 2);
        assert_eq!(stack.github.revoked(), 2);
        assert!(tokens.contains(&json!({
            "repositories": ["web"],
            "permissions": { "contents": "read" }
        })));
        let log = owner.logs(&text(&deployment, "id")?).await?;
        assert!(
            log.contains("leak ••••••") && !log.contains("ghs_"),
            "{log}"
        );

        let public = owner
            .create_application(&text(&project, "id")?, "site", "user/site")
            .await?;
        stack.publish("user/site", &website("public"))?;
        owner.deploy_live(&text(&public, "id")?).await?;

        let compose = "services: {web: {build: {context: site}, ports: ['3000']}}";
        stack.publish_files(
            PRIVATE_REPOSITORY,
            &[
                ("compose.yml", compose),
                ("site/Dockerfile", &website("stack")),
            ],
        )?;
        let settings = json!({
            "repository": PRIVATE_REPOSITORY, "branch": "main", "port": 3000,
            "health_path": "/health", "memory_mb": 128, "cpu_millis": 500, "source": "compose"
        });
        let saved = owner
            .call(
                Method::PUT,
                &format!("/api/v1/apps/{application_id}"),
                Some(&settings),
            )
            .await?;
        assert_eq!(saved.status(), StatusCode::OK);
        owner.deploy_live(&application_id).await?;
        assert_eq!(
            stack.visit(&text(&application, "hostname")?, "/").await?.1,
            "stack"
        );
        let tokens = stack.github.tokens().len();
        assert_eq!(stack.github.revoked(), tokens);

        let stored =
            stack.query("SELECT encode(sealed_private_key, 'escape') FROM github_connections")?;
        assert!(!stored.is_empty() && !stored.contains("PRIVATE KEY"));
        owner.cookie.clone()
    };

    stack.crash_server().await?;
    stack.start_server().await?;
    let owner = Owner {
        stack: &stack,
        cookie,
    };
    owner.get("/api/v1/github/repositories").await?;
    let removed = owner.call(Method::DELETE, "/api/v1/github", None).await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let missing = owner
        .call(Method::GET, "/api/v1/github/repositories", None)
        .await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_can_only_be_finished_by_the_owner_who_started_it() -> Result<()> {
    let stack = Stack::start().await?;
    let owner = stack.register().await?;
    for (method, path) in [
        (Method::GET, "/api/v1/github"),
        (Method::POST, "/api/v1/github"),
        (Method::DELETE, "/api/v1/github"),
        (Method::POST, "/api/v1/github/registration"),
        (Method::GET, "/api/v1/github/repositories"),
    ] {
        let origin = stack.url("");
        let response = stack
            .send(method, path, &[("origin", &origin)], None)
            .await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
    }

    let finish = async |code: &str, state: &str| -> Result<String> {
        let body = json!({ "code": code, "state": state });
        let response = owner
            .call(Method::POST, "/api/v1/github", Some(&body))
            .await?;
        ensure!(
            !response.status().is_success(),
            "the connection was accepted"
        );
        let error: Value = response.json().await?;
        text(&error["error"], "code")
    };
    let expired = "github_registration_expired";
    assert_eq!(finish(REGISTRATION_CODE, "").await?, expired);
    let begin = async || -> Result<String> {
        let registration: Value = owner
            .call(Method::POST, "/api/v1/github/registration", None)
            .await?
            .json()
            .await?;
        let manifest: Value = serde_json::from_str(&text(&registration, "manifest")?)?;
        assert_eq!(manifest["public"], false);
        assert_eq!(
            manifest["default_permissions"],
            json!({ "contents": "read", "metadata": "read" })
        );
        let url = text(&registration, "url")?;
        assert!(url.starts_with(&stack.git_origin()));
        Ok(url.split_once("?state=").context("no state")?.1.to_owned())
    };
    let replaced = begin().await?;
    let state = begin().await?;
    assert_eq!(finish(REGISTRATION_CODE, &replaced).await?, expired);
    assert_eq!(finish("../user", &state).await?, "invalid_request");
    assert_eq!(finish("wrong-code", &state).await?, "github_refused");
    assert_eq!(finish(REGISTRATION_CODE, &state).await?, expired);

    connect(&owner).await?;
    let again = owner
        .call(Method::POST, "/api/v1/github/registration", None)
        .await?;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_connects_github_in_the_browser() -> Result<()> {
    let stack = Stack::start().await?;
    stack.register().await?;
    stack.publish(PRIVATE_REPOSITORY, &website("private"))?;
    let origin = stack.git_origin();
    run_browser_test(&stack, "github", &[("DEPLY_E2E_GITHUB", &origin)]).await
}

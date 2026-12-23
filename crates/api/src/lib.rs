mod accounts;
mod applications;
mod auth;
mod backups;
mod cookie;
mod databases;
mod deployments;
mod domains;
mod environment;
mod error;
mod events;
mod extract;
mod github;
mod guard;
mod panel;
mod projects;
mod registries;
mod two_factor;

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{from_fn, from_fn_with_state},
    routing::{delete, get, post, put},
};
use deply_auth::{PasswordHasher, PasswordHashingFailed, RateLimiter};
use deply_database::Database;
use deply_deployment::{DeploymentEngine, Events};
use deply_monitoring::{Monitor, ServerUsage};
use deply_secrets::SecretKey;
use serde_json::{Value, json};
use tower_http::{set_header::SetResponseHeaderLayer, timeout::TimeoutLayer};
use url::Url;

use error::ApiError;
use github::PendingRegistrations;

const MAX_BODY_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_AUTH_ATTEMPTS: u32 = 10;
const AUTH_WINDOW: Duration = Duration::from_mins(1);
const MAX_SECOND_FACTOR_ATTEMPTS: u32 = 10;
const SECOND_FACTOR_WINDOW: Duration = Duration::from_mins(15);

const SECURITY_HEADERS: [(HeaderName, HeaderValue); 5] = [
    (
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    ),
    (
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    ),
    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    (
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    ),
    (
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    ),
];

#[derive(Clone)]
struct PanelAddress {
    host: String,
    origin: String,
}

#[derive(Clone)]
enum Entrance {
    Local(PanelAddress),
    Public,
}

#[derive(Clone)]
pub struct ApiState {
    database: Database,
    engine: Arc<DeploymentEngine>,
    events: Events,
    monitor: Arc<Monitor>,
    hasher: PasswordHasher,
    auth_limiter: Arc<RateLimiter>,
    second_factor_limiter: Arc<RateLimiter>,
    secret_key: SecretKey,
    entrance: Entrance,
    local_host: Arc<str>,
    github_registration: Arc<PendingRegistrations>,
    proxy_port: u16,
}

impl ApiState {
    #[must_use]
    pub fn for_visitors(&self) -> Self {
        Self {
            entrance: Entrance::Public,
            ..self.clone()
        }
    }

    async fn panel_address(&self) -> Result<Option<PanelAddress>, ApiError> {
        Ok(match &self.entrance {
            Entrance::Local(address) => Some(address.clone()),
            Entrance::Public => self
                .engine
                .panel_authority()
                .await?
                .map(|host| PanelAddress {
                    origin: format!("https://{host}"),
                    host,
                }),
        })
    }

    pub fn new(
        database: Database,
        engine: Arc<DeploymentEngine>,
        events: Events,
        monitor: Arc<Monitor>,
        secret_key: SecretKey,
        public_url: &Url,
        proxy_port: u16,
    ) -> Result<Self, PasswordHashingFailed> {
        Ok(Self {
            database,
            engine,
            events,
            monitor,
            hasher: PasswordHasher::new()?,
            auth_limiter: Arc::new(RateLimiter::new(MAX_AUTH_ATTEMPTS, AUTH_WINDOW)),
            second_factor_limiter: Arc::new(RateLimiter::new(
                MAX_SECOND_FACTOR_ATTEMPTS,
                SECOND_FACTOR_WINDOW,
            )),
            secret_key,
            local_host: public_url.authority().into(),
            entrance: Entrance::Local(PanelAddress {
                host: public_url.authority().to_owned(),
                origin: public_url.origin().ascii_serialization(),
            }),
            github_registration: Arc::default(),
            proxy_port,
        })
    }
}

pub fn router(state: ApiState) -> Router {
    let credentials = Router::new()
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .layer(from_fn_with_state(state.clone(), guard::limit_attempts));
    let account = Router::new()
        .route("/auth/two-factor", post(two_factor::enroll))
        .route("/auth/two-factor/confirm", post(two_factor::confirm))
        .route("/auth/two-factor/disable", post(two_factor::disable))
        .route("/auth/password", put(auth::change_password))
        .route_layer(from_fn_with_state(state.clone(), guard::limit_attempts));
    let owner = Router::new()
        .route(
            "/accounts",
            post(accounts::create)
                .layer(from_fn_with_state(state.clone(), guard::limit_attempts))
                .get(accounts::list),
        )
        .route("/accounts/{id}", delete(accounts::remove))
        .route(
            "/server/domain",
            put(domains::set_server_domain).delete(domains::remove_server_domain),
        )
        .route("/server/panel", put(domains::set_panel_visibility))
        .route_layer(from_fn(guard::require_owner));
    let shared = Router::new()
        .merge(owner)
        .route("/projects", get(projects::list).post(projects::create))
        .route(
            "/projects/{id}/apps",
            get(applications::list).post(applications::create),
        )
        .route("/apps", get(applications::summarize))
        .route(
            "/apps/{id}",
            get(applications::find)
                .put(applications::update)
                .delete(applications::remove),
        )
        .route("/apps/{id}/visibility", put(applications::set_visibility))
        .route(
            "/apps/{id}/deploy-on-push",
            put(applications::set_deploy_on_push),
        )
        .route("/apps/{id}/status", get(applications::status))
        .route("/apps/{id}/services", get(applications::services))
        .route("/apps/{id}/metrics", get(applications::metrics))
        .route("/apps/{id}/start", post(applications::start))
        .route("/apps/{id}/stop", post(applications::stop))
        .route("/apps/{id}/restart", post(applications::restart))
        .route("/apps/{id}/logs", get(events::application_logs))
        .route("/apps/{id}/environment", get(environment::list))
        .route(
            "/apps/{id}/environment/{name}",
            put(environment::set).delete(environment::remove),
        )
        .route("/apps/{id}/domains", post(domains::add))
        .route("/domains", get(domains::list))
        .route("/domains/{id}", delete(domains::remove))
        .route("/domains/{id}/check", post(domains::check))
        .route("/projects/{id}/databases", post(databases::create))
        .route("/databases", get(databases::list))
        .route(
            "/databases/{id}",
            get(databases::find).delete(databases::remove),
        )
        .route(
            "/databases/{id}/apps/{application_id}",
            put(databases::connect).delete(databases::disconnect),
        )
        .route("/databases/{id}/backups", post(databases::back_up))
        .route(
            "/databases/{id}/backups/{backup_id}/restore",
            post(databases::restore),
        )
        .route(
            "/databases/{id}/backups/{backup_id}/download",
            get(backups::download_database),
        )
        .route(
            "/apps/{id}/backups",
            get(backups::list).post(backups::create),
        )
        .route(
            "/apps/{id}/backups/{backup_id}/restore",
            post(backups::restore),
        )
        .route(
            "/apps/{id}/backups/{backup_id}/download",
            get(backups::download),
        )
        .route("/apps/{id}/deploy", post(deployments::create))
        .route("/apps/{id}/deployments", get(deployments::list))
        .route("/deployments", get(deployments::recent))
        .route("/deployments/{id}", get(deployments::find))
        .route("/deployments/{id}/stages", get(deployments::stages))
        .route("/deployments/{id}/logs", get(deployments::logs))
        .route("/deployments/{id}/cancel", post(deployments::cancel))
        .route("/deployments/{id}/restore", post(deployments::restore))
        .route(
            "/github",
            get(github::find)
                .post(github::connect)
                .delete(github::disconnect),
        )
        .route("/github/registration", post(github::register))
        .route("/github/repositories", get(github::repositories))
        .route("/registries", get(registries::list).put(registries::save))
        .route("/registries/{id}", delete(registries::remove))
        .route("/server", get(server))
        .route("/ws", get(events::connect))
        .route_layer(from_fn(guard::require_member_two_factor));
    let protected = account
        .route("/auth/logout", post(auth::logout))
        .route("/auth/session", get(auth::session))
        .merge(shared)
        .route_layer(from_fn_with_state(state.clone(), guard::require_session));
    let router = Router::new()
        .route("/health", get(health))
        .nest("/api/v1", credentials.merge(protected))
        .fallback(panel::serve)
        .method_not_allowed_fallback(|| async { ApiError::MethodNotAllowed })
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(from_fn_with_state(
            state.clone(),
            guard::reject_foreign_requests,
        ))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        .layer(from_fn(guard::log_request))
        .with_state(state);
    SECURITY_HEADERS
        .into_iter()
        .fold(router, |router, (name, value)| {
            router.layer(SetResponseHeaderLayer::if_not_present(name, value))
        })
}

pub fn public_router(state: &ApiState) -> Router {
    router(state.for_visitors())
        .layer(SetResponseHeaderLayer::overriding(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        ))
        .layer(from_fn(guard::identify_visitor))
}

async fn health(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    state.database.ping().await?;
    Ok(Json(json!({ "status": "ok" })))
}

async fn server(State(state): State<ApiState>) -> Json<ServerUsage> {
    Json(state.monitor.server())
}

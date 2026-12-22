mod auth;
mod cookie;
mod error;
mod extract;
mod guard;
mod resources;

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{from_fn, from_fn_with_state},
    routing::{get, post},
};
use deply_auth::{PasswordHasher, PasswordHashingFailed, RateLimiter};
use deply_database::Database;
use serde_json::{Value, json};
use tower_http::{set_header::SetResponseHeaderLayer, timeout::TimeoutLayer};
use url::Url;

use error::ApiError;

const MAX_BODY_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_AUTH_ATTEMPTS: u32 = 10;
const AUTH_WINDOW: Duration = Duration::from_mins(1);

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
pub struct ApiState {
    database: Database,
    hasher: PasswordHasher,
    auth_limiter: Arc<RateLimiter>,
    origin: Arc<str>,
    host: Arc<str>,
}

impl ApiState {
    pub fn new(database: Database, public_url: &Url) -> Result<Self, PasswordHashingFailed> {
        Ok(Self {
            database,
            hasher: PasswordHasher::new()?,
            auth_limiter: Arc::new(RateLimiter::new(MAX_AUTH_ATTEMPTS, AUTH_WINDOW)),
            origin: public_url.origin().ascii_serialization().into(),
            host: public_url.authority().into(),
        })
    }
}

pub fn router(state: ApiState) -> Router {
    let credentials = Router::new()
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .layer(from_fn_with_state(state.clone(), guard::limit_attempts));
    let protected = Router::new()
        .route("/auth/logout", post(auth::logout))
        .route("/auth/session", get(auth::session))
        .route(
            "/projects",
            get(resources::list_projects).post(resources::create_project),
        )
        .route(
            "/projects/{id}/apps",
            get(resources::list_applications).post(resources::create_application),
        )
        .route("/apps/{id}", get(resources::find_application))
        .route("/apps/{id}/deploy", post(resources::deploy))
        .route("/apps/{id}/deployments", get(resources::list_deployments))
        .route("/deployments/{id}", get(resources::find_deployment))
        .route("/deployments/{id}/logs", get(resources::list_logs))
        .route_layer(from_fn_with_state(state.clone(), guard::require_session));
    let router = Router::new()
        .route("/health", get(health))
        .nest("/api/v1", credentials.merge(protected))
        .fallback(|| async { ApiError::NotFound })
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
            router.layer(SetResponseHeaderLayer::overriding(name, value))
        })
}

async fn health(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    state.database.ping().await?;
    Ok(Json(json!({ "status": "ok" })))
}

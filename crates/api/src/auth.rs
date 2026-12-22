use std::net::{IpAddr, SocketAddr};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
};
use deply_auth::{Password, generate_session_token, hash_setup_code, hash_token};
use deply_core::EmailAddress;
use deply_database::{AuditEntry, AuditResult, DatabaseError, NewSession, SessionRecord};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiState, cookie, error::ApiError, extract::JsonBody};

type SessionCookie = [(HeaderName, HeaderValue); 1];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    setup_code: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    email: String,
    password: String,
}

pub async fn register(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    JsonBody(registration): JsonBody<Registration>,
) -> Result<(StatusCode, SessionCookie, Json<Value>), ApiError> {
    let email = EmailAddress::try_from(normalize_email(&registration.email))?;
    let password = Password::try_from(registration.password)
        .map_err(|error| ApiError::InvalidRequest(error.to_string()))?;
    let password_hash = state.hasher.hash(password).await?;
    let token = generate_session_token().map_err(|_| ApiError::Internal)?;
    let registered = state
        .database
        .register_owner(
            &email,
            &password_hash,
            &hash_setup_code(&registration.setup_code),
            NewSession {
                token_hash: &hash_token(token.expose()),
                replaced_token_hash: None,
                ip: address.ip(),
            },
        )
        .await;
    if matches!(registered, Err(DatabaseError::InvalidSetupCode)) {
        record_rejection(&state, "auth.register", address.ip()).await?;
    }
    let session = registered?;
    Ok((
        StatusCode::CREATED,
        set_cookie(cookie::store(&token))?,
        Json(describe(&session.email)),
    ))
}

pub async fn login(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    JsonBody(credentials): JsonBody<Credentials>,
) -> Result<(SessionCookie, Json<Value>), ApiError> {
    let email = normalize_email(&credentials.email);
    let user = state.database.find_password_hash(&email).await?;
    let (user_id, stored_hash) = user.unzip();
    let is_valid = match Password::try_from(credentials.password) {
        Ok(password) => state.hasher.verify(password, stored_hash).await?,
        Err(_) => false,
    };
    let (true, Some(user_id)) = (is_valid, user_id) else {
        record_rejection(&state, "auth.login", address.ip()).await?;
        return Err(ApiError::InvalidCredentials);
    };
    let token = generate_session_token().map_err(|_| ApiError::Internal)?;
    state
        .database
        .start_session(
            user_id,
            NewSession {
                token_hash: &hash_token(token.expose()),
                replaced_token_hash: cookie::session_token(&headers).map(hash_token).as_deref(),
                ip: address.ip(),
            },
        )
        .await?;
    Ok((set_cookie(cookie::store(&token))?, Json(describe(&email))))
}

pub async fn logout(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    headers: HeaderMap,
) -> Result<(StatusCode, SessionCookie), ApiError> {
    let token = cookie::session_token(&headers).ok_or(ApiError::Unauthenticated)?;
    state
        .database
        .end_session(&hash_token(token), session.user_id, address.ip())
        .await?;
    Ok((StatusCode::NO_CONTENT, set_cookie(cookie::clear())?))
}

pub async fn session(Extension(session): Extension<SessionRecord>) -> Json<Value> {
    Json(describe(&session.email))
}

fn describe(email: &str) -> Value {
    json!({ "email": email })
}

fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

fn set_cookie(value: Option<HeaderValue>) -> Result<SessionCookie, ApiError> {
    Ok([(header::SET_COOKIE, value.ok_or(ApiError::Internal)?)])
}

async fn record_rejection(
    state: &ApiState,
    action: &'static str,
    ip: IpAddr,
) -> Result<(), DatabaseError> {
    state
        .database
        .record_audit(AuditEntry {
            user_id: None,
            action,
            resource: "session",
            ip,
            result: AuditResult::Failure,
        })
        .await
}

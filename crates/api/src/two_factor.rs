use std::{
    fmt::Write,
    net::{IpAddr, SocketAddr},
};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
};
use deply_auth::{Password, TwoFactorSecret, hash_token};
use deply_core::UserId;
use deply_database::{LoginRecord, SessionRecord};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use url::Url;

use crate::{ApiState, auth::record_rejection, cookie, error::ApiError, extract::JsonBody};

const ISSUER: &str = "Deply";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentRequest {
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmationRequest {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovalRequest {
    password: String,
    code: String,
}

#[derive(Serialize)]
pub struct Enrollment {
    secret: String,
    qr_size: i32,
    qr_path: String,
}

pub async fn enroll(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    JsonBody(request): JsonBody<EnrollmentRequest>,
) -> Result<(StatusCode, Json<Enrollment>), ApiError> {
    require_password(&state, &session, request.password, address.ip()).await?;
    let secret = TwoFactorSecret::generate().map_err(|_| ApiError::Internal)?;
    let sealed = state
        .secret_key
        .seal(&context(session.user_id), secret.as_bytes())?;
    state
        .database
        .save_pending_two_factor(session.user_id, &sealed)
        .await?;
    let secret = secret.encoded();
    let (qr_size, qr_path) = draw(&enrollment_url(&session.email, &secret)?)?;
    Ok((
        StatusCode::CREATED,
        Json(Enrollment {
            secret,
            qr_size,
            qr_path,
        }),
    ))
}

pub async fn confirm(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    headers: HeaderMap,
    JsonBody(request): JsonBody<ConfirmationRequest>,
) -> Result<StatusCode, ApiError> {
    let token = cookie::session_token(&headers).ok_or(ApiError::Unauthenticated)?;
    let sealed = state
        .database
        .find_pending_two_factor(session.user_id)
        .await?;
    let step = matching_step(&state, session.user_id, &sealed, &request.code)?
        .ok_or(ApiError::InvalidSecondFactor)?;
    state
        .database
        .enable_two_factor(
            session.user_id,
            &sealed,
            step,
            &hash_token(token),
            address.ip(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn disable(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    JsonBody(request): JsonBody<RemovalRequest>,
) -> Result<StatusCode, ApiError> {
    if !session.is_owner {
        return Err(ApiError::TwoFactorRequired);
    }
    let login = require_password(&state, &session, request.password, address.ip()).await?;
    require_second_factor(&state, &login, Some(&request.code), address.ip()).await?;
    state
        .database
        .disable_two_factor(session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn require_second_factor(
    state: &ApiState,
    login: &LoginRecord,
    code: Option<&str>,
    ip: IpAddr,
) -> Result<(), ApiError> {
    let Some(sealed) = &login.sealed_two_factor_secret else {
        return Ok(());
    };
    let code = code.ok_or(ApiError::SecondFactorRequired)?;
    if !state
        .second_factor_limiter
        .try_acquire(IpAddr::from(login.user_id.0.into_bytes()))
    {
        return Err(ApiError::TooManySecondFactors);
    }
    if let Some(step) = matching_step(state, login.user_id, sealed, code)?
        && state
            .database
            .use_two_factor_step(login.user_id, step)
            .await?
    {
        return Ok(());
    }
    record_rejection(state, "auth.second_factor", ip).await?;
    Err(ApiError::InvalidSecondFactor)
}

pub async fn require_password(
    state: &ApiState,
    session: &SessionRecord,
    password: String,
    ip: IpAddr,
) -> Result<LoginRecord, ApiError> {
    let login = state.database.find_login(&session.email).await?;
    let stored = login.as_ref().map(|login| login.password_hash.clone());
    let is_valid = match Password::try_from(password) {
        Ok(password) => state.hasher.verify(password, stored).await?,
        Err(_) => false,
    };
    if let Some(login) = login.filter(|_| is_valid) {
        return Ok(login);
    }
    record_rejection(state, "auth.password", ip).await?;
    Err(ApiError::WrongPassword)
}

fn matching_step(
    state: &ApiState,
    user_id: UserId,
    sealed: &[u8],
    code: &str,
) -> Result<Option<i64>, ApiError> {
    let secret = state.secret_key.open(&context(user_id), sealed)?;
    let now = OffsetDateTime::now_utc().unix_timestamp();
    Ok(TwoFactorSecret::from_bytes(secret).matching_step(code, now))
}

fn context(user_id: UserId) -> String {
    format!("two-factor/{user_id}")
}

fn enrollment_url(email: &str, secret: &str) -> Result<Url, ApiError> {
    let mut url: Url = "otpauth://totp".parse().map_err(|_| ApiError::Internal)?;
    url.set_path(&format!("{ISSUER}:{email}"));
    url.query_pairs_mut()
        .append_pair("secret", secret)
        .append_pair("issuer", ISSUER);
    Ok(url)
}

fn draw(url: &Url) -> Result<(i32, String), ApiError> {
    let code =
        QrCode::encode_text(url.as_str(), QrCodeEcc::Medium).map_err(|_| ApiError::Internal)?;
    let mut path = String::new();
    for y in 0..code.size() {
        for x in (0..code.size()).filter(|x| code.get_module(*x, y)) {
            write!(path, "M{x} {y}h1v1h-1z").map_err(|_| ApiError::Internal)?;
        }
    }
    Ok((code.size(), path))
}

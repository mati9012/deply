use std::{
    net::{IpAddr, SocketAddr},
    time::Instant,
};

use axum::{
    Extension,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, Method, header},
    middleware::Next,
    response::Response,
};
use deply_auth::hash_token;
use deply_core::ApplicationId;
use deply_database::SessionRecord;

use crate::{ApiState, cookie, error::ApiError};

const FETCH_SITE_HEADER: &str = "sec-fetch-site";
const FORWARDED_HEADER: &str = "x-forwarded-for";

pub async fn require_session(
    State(state): State<ApiState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = cookie::session_token(request.headers()).ok_or(ApiError::Unauthenticated)?;
    let session = state
        .database
        .find_session(&hash_token(token))
        .await?
        .ok_or(ApiError::Unauthenticated)?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

pub async fn require_member_two_factor(
    Extension(session): Extension<SessionRecord>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if session.is_owner || session.has_two_factor {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::TwoFactorRequired)
    }
}

pub async fn require_owner(
    Extension(session): Extension<SessionRecord>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if session.is_owner {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::OwnerRequired)
    }
}

pub async fn require_control(
    state: &ApiState,
    session: &SessionRecord,
    id: ApplicationId,
) -> Result<(), ApiError> {
    if session.is_owner || !state.engine.has_server_access(id).await? {
        Ok(())
    } else {
        Err(ApiError::ServerAccessProtected)
    }
}

pub async fn limit_attempts(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if state.auth_limiter.try_acquire(address.ip()) {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::TooManyAttempts)
    }
}

pub async fn reject_foreign_requests(
    State(state): State<ApiState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let host = request
        .uri()
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| text(request.headers(), header::HOST.as_str()));
    let panel = state
        .panel_address()
        .await?
        .ok_or(ApiError::ForeignRequest)?;
    let is_safe_method = matches!(*request.method(), Method::GET | Method::HEAD);
    if host == Some(&*panel.host)
        && (is_safe_method || is_same_origin(request.headers(), &panel.origin))
    {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::ForeignRequest)
    }
}

pub async fn is_from_panel(headers: &HeaderMap, state: &ApiState) -> Result<bool, ApiError> {
    let panel = state.panel_address().await?;
    Ok(headers.contains_key(header::ORIGIN)
        && panel.is_some_and(|panel| is_same_origin(headers, &panel.origin)))
}

pub async fn identify_visitor(mut request: Request, next: Next) -> Result<Response, ApiError> {
    let address: IpAddr = text(request.headers(), FORWARDED_HEADER)
        .and_then(|addresses| addresses.rsplit(',').next()?.trim().parse().ok())
        .ok_or(ApiError::ForeignRequest)?;
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((address, 0))));
    Ok(next.run(request).await)
}

pub async fn log_request(request: Request, next: Next) -> Response {
    let started_at = Instant::now();
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    tracing::info!(
        %method,
        path,
        status = response.status().as_u16(),
        duration_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX),
        "request"
    );
    response
}

fn is_same_origin(headers: &HeaderMap, origin: &str) -> bool {
    let is_trusted_site = !headers.contains_key(FETCH_SITE_HEADER)
        || matches!(
            text(headers, FETCH_SITE_HEADER),
            Some("same-origin" | "none")
        );
    let is_trusted_origin = !headers.contains_key(header::ORIGIN)
        || text(headers, header::ORIGIN.as_str()) == Some(origin);
    is_trusted_site && is_trusted_origin
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

#[cfg(test)]
mod tests {
    use super::is_same_origin;
    use axum::http::{HeaderMap, HeaderValue};

    const ORIGIN: &str = "http://localhost:8080";

    fn headers(entries: &[(&'static str, &'static str)]) -> HeaderMap {
        entries
            .iter()
            .map(|(name, value)| {
                (
                    axum::http::HeaderName::from_static(name),
                    HeaderValue::from_static(value),
                )
            })
            .collect()
    }

    #[test]
    fn trusts_only_the_panel_itself_and_non_browser_clients() {
        assert!(is_same_origin(&headers(&[]), ORIGIN));
        assert!(is_same_origin(
            &headers(&[("origin", ORIGIN), ("sec-fetch-site", "same-origin")]),
            ORIGIN
        ));
        for foreign in [
            headers(&[("origin", "http://evil.example")]),
            headers(&[("origin", "null")]),
            headers(&[("origin", "http://localhost:8081")]),
            headers(&[("sec-fetch-site", "cross-site")]),
            headers(&[("sec-fetch-site", "same-site")]),
            headers(&[("origin", ORIGIN), ("sec-fetch-site", "cross-site")]),
        ] {
            assert!(!is_same_origin(&foreign, ORIGIN), "{foreign:?}");
        }
    }
}

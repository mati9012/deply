use axum::http::{HeaderMap, HeaderValue, header};
use deply_auth::SecretToken;

const SESSION_COOKIE: &str = "__Host-deply_session";
const ATTRIBUTES: &str = "Path=/; HttpOnly; Secure; SameSite=Strict";
const MAX_AGE_SECONDS: u32 = 7 * 24 * 60 * 60;

pub fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == SESSION_COOKIE).then_some(value))
}

pub fn store(token: &SecretToken) -> Option<HeaderValue> {
    let mut value = HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={}; {ATTRIBUTES}; Max-Age={MAX_AGE_SECONDS}",
        token.expose()
    ))
    .ok()?;
    value.set_sensitive(true);
    Some(value)
}

pub fn clear() -> Option<HeaderValue> {
    HeaderValue::from_str(&format!("{SESSION_COOKIE}=; {ATTRIBUTES}; Max-Age=0")).ok()
}

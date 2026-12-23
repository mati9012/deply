use axum::{
    extract::State,
    http::{HeaderValue, Method, Uri, header},
    response::{IntoResponse, Response},
};
use rust_embed::RustEmbed;

use crate::{ApiState, error::ApiError};

const ENTRY: &str = "index.html";
const HASHED_FILES: &str = "assets/";
const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self'; \
     connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action";
const REVALIDATED: HeaderValue = HeaderValue::from_static("no-cache");
const IMMUTABLE: HeaderValue = HeaderValue::from_static("public, max-age=31536000, immutable");

#[derive(RustEmbed)]
#[folder = "../../apps/web/dist"]
#[allow_missing = true]
struct PanelFiles;

pub async fn serve(
    State(state): State<ApiState>,
    method: Method,
    uri: Uri,
) -> Result<Response, ApiError> {
    let path = uri.path().trim_start_matches('/');
    if !matches!(method, Method::GET | Method::HEAD) || path == "api" || path.starts_with("api/") {
        return Err(ApiError::NotFound);
    }
    let is_file = path
        .rsplit('/')
        .next()
        .is_some_and(|name| name.contains('.'));
    let name = if is_file { path } else { ENTRY };
    let content_type = content_type(name).ok_or(ApiError::NotFound)?;
    let file = PanelFiles::get(name).ok_or(ApiError::NotFound)?;
    let caching = if name.starts_with(HASHED_FILES) {
        IMMUTABLE
    } else {
        REVALIDATED
    };
    let policy = format!(
        "{CONTENT_SECURITY_POLICY} {}/settings/apps/new",
        state.engine.github_origin()
    );
    let policy = HeaderValue::try_from(policy).map_err(|_| ApiError::Internal)?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CONTENT_SECURITY_POLICY, policy),
            (header::CACHE_CONTROL, caching),
        ],
        file.data,
    )
        .into_response())
}

fn content_type(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

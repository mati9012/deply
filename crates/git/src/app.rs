use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use deply_core::{RegistrationCode, RepositoryName};
use reqwest::{Method, RequestBuilder, StatusCode};
use ring::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use rustls_pki_types::{PrivatePkcs1KeyDer, pem::PemObject};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{GitHub, read_limited};

const CLOCK_DRIFT_SECONDS: u64 = 60;
const SIGNATURE_LIFETIME_SECONDS: u64 = 300;
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 10;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum GitHubAppError {
    #[error("GitHub refused the request")]
    Refused,
    #[error("GitHub did not respond correctly")]
    Unavailable,
    #[error("the private key of the GitHub App is damaged")]
    DamagedKey,
}

pub struct AppKey {
    pub app_id: i64,
    pub private_key: String,
}

#[derive(Deserialize)]
pub struct RegisteredApp {
    pub id: i64,
    pub slug: String,
    pub owner: Account,
    #[serde(rename = "pem")]
    pub private_key: String,
}

#[derive(Deserialize)]
pub struct Account {
    pub login: String,
}

#[derive(Deserialize)]
pub struct Repository {
    pub full_name: RepositoryName,
    pub private: bool,
    pub default_branch: String,
}

#[derive(Deserialize)]
struct RepositoryPage {
    total_count: usize,
    repositories: Vec<Repository>,
}

#[derive(Deserialize)]
struct Installation {
    id: i64,
    suspended_at: Option<String>,
}

#[derive(Deserialize)]
pub struct AccessToken {
    token: String,
}

impl AccessToken {
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.token
    }
}

impl GitHub {
    pub async fn register_app(
        &self,
        code: &RegistrationCode,
    ) -> Result<RegisteredApp, GitHubAppError> {
        let request = self.api(
            Method::POST,
            &format!("/app-manifests/{code}/conversions"),
            None,
        );
        read(request).await
    }

    pub async fn list_repositories(&self, key: &AppKey) -> Result<Vec<Repository>, GitHubAppError> {
        let signature = sign(key)?;
        let installations: Vec<Installation> = read(self.api(
            Method::GET,
            &format!("/app/installations?per_page={PAGE_SIZE}"),
            Some(&signature),
        ))
        .await?;
        let mut repositories = Vec::new();
        for installation in installations {
            if installation.suspended_at.is_some() {
                continue;
            }
            let token = self
                .create_token(
                    installation.id,
                    &signature,
                    &json!({ "permissions": { "metadata": "read" } }),
                )
                .await?;
            let listed = self.installation_repositories(&token).await;
            self.revoke(&token).await;
            repositories.extend(listed?);
        }
        Ok(repositories)
    }

    pub async fn open_repository(
        &self,
        key: &AppKey,
        repository: &RepositoryName,
    ) -> Result<Option<AccessToken>, GitHubAppError> {
        let signature = sign(key)?;
        let request = self.api(
            Method::GET,
            &format!("/repos/{repository}/installation"),
            Some(&signature),
        );
        let response = request
            .send()
            .await
            .map_err(|_| GitHubAppError::Unavailable)?;
        if response.status() == StatusCode::NOT_FOUND || response.status().is_redirection() {
            return Ok(None);
        }
        let installation: Installation = decode(response).await?;
        let name = repository
            .as_str()
            .split_once('/')
            .map_or(repository.as_str(), |(_, name)| name);
        self.create_token(
            installation.id,
            &signature,
            &json!({ "repositories": [name], "permissions": { "contents": "read" } }),
        )
        .await
        .map(Some)
    }

    pub async fn revoke(&self, token: &AccessToken) {
        let request = self.api(Method::DELETE, "/installation/token", Some(token.expose()));
        match request.send().await {
            Ok(response) if response.status() == StatusCode::NO_CONTENT => {}
            Ok(response) => {
                tracing::warn!(status = %response.status(), "a GitHub token was not revoked");
            }
            Err(error) => tracing::warn!(?error, "a GitHub token was not revoked"),
        }
    }

    async fn create_token(
        &self,
        installation: i64,
        signature: &str,
        scope: &Value,
    ) -> Result<AccessToken, GitHubAppError> {
        let path = format!("/app/installations/{installation}/access_tokens");
        read(self.api(Method::POST, &path, Some(signature)).json(scope)).await
    }

    async fn installation_repositories(
        &self,
        token: &AccessToken,
    ) -> Result<Vec<Repository>, GitHubAppError> {
        let mut repositories = Vec::new();
        for page in 1..=MAX_PAGES {
            let path = format!("/installation/repositories?per_page={PAGE_SIZE}&page={page}");
            let found: RepositoryPage =
                read(self.api(Method::GET, &path, Some(token.expose()))).await?;
            let is_last = page * PAGE_SIZE >= found.total_count;
            repositories.extend(found.repositories);
            if is_last {
                break;
            }
        }
        Ok(repositories)
    }

    pub(crate) fn api(
        &self,
        method: Method,
        path: &str,
        credential: Option<&str>,
    ) -> RequestBuilder {
        let url = format!("{}{path}", self.api_origin.as_str().trim_end_matches('/'));
        let request = self
            .client
            .request(method, url)
            .header("accept", "application/vnd.github+json");
        match credential {
            Some(credential) => request.bearer_auth(credential),
            None => request,
        }
    }
}

async fn read<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, GitHubAppError> {
    let response = request
        .send()
        .await
        .map_err(|_| GitHubAppError::Unavailable)?;
    decode(response).await
}

async fn decode<T: DeserializeOwned>(mut response: reqwest::Response) -> Result<T, GitHubAppError> {
    match response.status() {
        StatusCode::OK | StatusCode::CREATED => {}
        StatusCode::UNAUTHORIZED
        | StatusCode::FORBIDDEN
        | StatusCode::NOT_FOUND
        | StatusCode::UNPROCESSABLE_ENTITY => return Err(GitHubAppError::Refused),
        status => {
            tracing::warn!(%status, "GitHub answered with an error");
            return Err(GitHubAppError::Unavailable);
        }
    }
    let body = read_limited(&mut response, MAX_RESPONSE_BYTES)
        .await
        .ok()
        .flatten()
        .ok_or(GitHubAppError::Unavailable)?;
    serde_json::from_slice(&body).map_err(|error| {
        tracing::warn!(?error, "GitHub answered with an unknown document");
        GitHubAppError::Unavailable
    })
}

fn sign(key: &AppKey) -> Result<String, GitHubAppError> {
    let encoded = PrivatePkcs1KeyDer::from_pem_slice(key.private_key.as_bytes())
        .map_err(|_| GitHubAppError::DamagedKey)?;
    let pair =
        RsaKeyPair::from_der(encoded.secret_pkcs1_der()).map_err(|_| GitHubAppError::DamagedKey)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| GitHubAppError::Unavailable)?
        .as_secs();
    let claims = json!({
        "iss": key.app_id.to_string(),
        "iat": now.saturating_sub(CLOCK_DRIFT_SECONDS),
        "exp": now + SIGNATURE_LIFETIME_SECONDS
    });
    let header = json!({ "alg": "RS256", "typ": "JWT" });
    let message = format!(
        "{}.{}",
        BASE64_URL_SAFE_NO_PAD.encode(header.to_string()),
        BASE64_URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let mut signature = vec![0; pair.public().modulus_len()];
    pair.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        message.as_bytes(),
        &mut signature,
    )
    .map_err(|_| GitHubAppError::DamagedKey)?;
    Ok(format!(
        "{message}.{}",
        BASE64_URL_SAFE_NO_PAD.encode(signature)
    ))
}

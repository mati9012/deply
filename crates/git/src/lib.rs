mod app;

use std::time::Duration;

use deply_core::{BranchName, CommitSha, Failure, RepositoryName};
use reqwest::{Client, ClientBuilder, Method, Response, StatusCode, redirect::Policy};
use serde::Deserialize;
use url::Url;

pub use app::{AccessToken, AppKey, GitHubAppError, Repository};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REFS_BYTES: usize = 16 * 1024 * 1024;
const ORIGIN: &str = "https://github.com";
const API_ORIGIN: &str = "https://api.github.com";
const MAX_COMMIT_BYTES: usize = 4 * 1024 * 1024;
const MAX_MESSAGE_CHARACTERS: usize = 200;
const TOKEN_USER: &str = "x-access-token";
const LENGTH_PREFIX: usize = 4;
const USER_AGENT: &str = concat!("deply/", env!("CARGO_PKG_VERSION"));

#[derive(Deserialize)]
struct CommitDetails {
    commit: CommitText,
}

#[derive(Deserialize)]
struct CommitText {
    message: String,
}

#[derive(Clone)]
pub struct GitHub {
    client: Client,
    origin: Url,
    api_origin: Url,
}

#[derive(Debug, thiserror::Error)]
pub enum GitHubError {
    #[error("the GitHub address is invalid")]
    Origin(#[from] url::ParseError),
    #[error("the GitHub client could not be created")]
    Client(#[from] reqwest::Error),
}

impl GitHub {
    pub fn connect() -> Result<Self, GitHubError> {
        Ok(Self::new(
            ORIGIN.parse()?,
            API_ORIGIN.parse()?,
            Client::builder(),
        )?)
    }

    pub fn new(
        origin: Url,
        api_origin: Url,
        client: ClientBuilder,
    ) -> Result<Self, reqwest::Error> {
        let client = client
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT)
            .build()?;
        Ok(Self {
            client,
            origin,
            api_origin,
        })
    }

    #[must_use]
    pub fn origin(&self) -> &str {
        self.origin.as_str().trim_end_matches('/')
    }

    #[must_use]
    pub fn clone_url(&self, repository: &RepositoryName) -> String {
        format!("{}/{repository}.git", self.origin())
    }

    pub async fn commit_subject(
        &self,
        repository: &RepositoryName,
        commit: &CommitSha,
        token: Option<&AccessToken>,
    ) -> Option<String> {
        let path = format!("/repos/{repository}/commits/{commit}");
        let request = self.api(Method::GET, &path, token.map(AccessToken::expose));
        let mut response = request.send().await.ok()?;
        if response.status() != StatusCode::OK {
            tracing::warn!(status = %response.status(), "GitHub did not return the commit message");
            return None;
        }
        let body = read_limited(&mut response, MAX_COMMIT_BYTES).await.ok()??;
        let details: CommitDetails = serde_json::from_slice(&body).ok()?;
        subject(&details.commit.message)
    }

    pub async fn resolve_commit(
        &self,
        repository: &RepositoryName,
        branch: &BranchName,
        token: Option<&AccessToken>,
    ) -> Result<CommitSha, Failure> {
        let url = format!(
            "{}/info/refs?service=git-upload-pack",
            self.clone_url(repository)
        );
        let mut request = self.client.get(url);
        if let Some(token) = token {
            request = request.basic_auth(TOKEN_USER, Some(token.expose()));
        }
        let mut response = request.send().await.map_err(|_| unreachable())?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                return Err(Failure::permanent(
                    "repository_not_found",
                    format!("{repository} does not exist on GitHub or Deply has no access to it."),
                ));
            }
            status if status.is_redirection() => {
                return Err(Failure::permanent(
                    "repository_moved",
                    format!("{repository} was renamed or moved. Use its current name."),
                ));
            }
            _ => return Err(unreachable()),
        }
        let advertisement = read_limited(&mut response, MAX_REFS_BYTES)
            .await
            .map_err(|_| unreachable())?
            .ok_or_else(|| {
                Failure::permanent(
                    "repository_too_large",
                    format!("{repository} has too many branches and tags."),
                )
            })?;
        find_branch(&advertisement, branch).ok_or_else(|| {
            Failure::permanent(
                "branch_not_found",
                format!("{repository} has no branch named {branch}."),
            )
        })
    }
}

async fn read_limited(
    response: &mut Response,
    limit: usize,
) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

fn subject(message: &str) -> Option<String> {
    let subject: String = message
        .lines()
        .next()?
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_MESSAGE_CHARACTERS)
        .collect();
    (!subject.trim().is_empty()).then_some(subject)
}

fn unreachable() -> Failure {
    Failure::transient("github_unavailable", "GitHub did not respond correctly.")
}

fn find_branch(advertisement: &[u8], branch: &BranchName) -> Option<CommitSha> {
    let wanted = format!("refs/heads/{branch}");
    let mut remaining = advertisement;
    while remaining.len() >= LENGTH_PREFIX {
        let (prefix, rest) = remaining.split_at(LENGTH_PREFIX);
        let length = usize::from_str_radix(std::str::from_utf8(prefix).ok()?, 16).ok()?;
        if length <= LENGTH_PREFIX {
            remaining = rest;
            continue;
        }
        let line = rest.get(..length - LENGTH_PREFIX)?;
        remaining = rest.get(length - LENGTH_PREFIX..)?;
        let reference = line.split(|byte| *byte == 0).next()?;
        let Ok(reference) = std::str::from_utf8(reference) else {
            continue;
        };
        if let Some((sha, name)) = reference.trim_end().split_once(' ')
            && name == wanted
        {
            return CommitSha::try_from(sha.to_owned()).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{find_branch, subject};
    use deply_core::{BranchName, InvalidValue};

    const SHA: &str = "a91f82d0a91f82d0a91f82d0a91f82d0a91f82d0";

    fn packet(line: &str) -> String {
        format!("{:04x}{line}", line.len() + 4)
    }

    #[test]
    fn finds_only_the_exact_branch() -> Result<(), InvalidValue> {
        let other = "b".repeat(40);
        let advertisement = [
            packet("# service=git-upload-pack\n"),
            "0000".to_owned(),
            packet(&format!(
                "{other} HEAD\0multi_ack symref=HEAD:refs/heads/main\n"
            )),
            packet(&format!("{other} refs/heads/main-old\n")),
            packet(&format!("{SHA} refs/heads/main\n")),
            packet(&format!("{other} refs/tags/main\n")),
            "0000".to_owned(),
        ]
        .concat();
        let main = BranchName::try_from("main".to_owned())?;
        let missing = BranchName::try_from("develop".to_owned())?;
        let found = find_branch(advertisement.as_bytes(), &main);
        assert_eq!(found.as_ref().map(|sha| sha.as_str()), Some(SHA));
        assert_eq!(find_branch(advertisement.as_bytes(), &missing), None);
        Ok(())
    }

    #[test]
    fn keeps_only_a_clean_first_line_of_the_message() {
        assert_eq!(
            subject("Fix \u{1b}[31mlogin\n\nDetails").as_deref(),
            Some("Fix [31mlogin")
        );
        assert_eq!(subject(""), None);
        assert_eq!(subject(&"a".repeat(500)).map(|line| line.len()), Some(200));
    }

    #[test]
    fn survives_malformed_input() -> Result<(), InvalidValue> {
        let main = BranchName::try_from("main".to_owned())?;
        for input in ["", "zzzz", "ffff", "0004", "0001", "0005", "000\u{fc}"] {
            assert_eq!(find_branch(input.as_bytes(), &main), None);
        }
        Ok(())
    }
}

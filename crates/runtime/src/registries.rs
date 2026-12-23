use base64::{Engine, prelude::BASE64_STANDARD};
use bollard::auth::DockerCredentials;
use deply_core::RegistryHost;
use serde_json::{Map, Value, json};

const DOCKER_HUB: &str = "docker.io";
const DOCKER_HUB_KEY: &str = "https://index.docker.io/v1/";

#[derive(Clone)]
pub struct RegistryLogin {
    pub host: RegistryHost,
    pub username: String,
    pub password: String,
}

impl RegistryLogin {
    fn key(&self) -> &str {
        match self.host.as_str() {
            DOCKER_HUB => DOCKER_HUB_KEY,
            host => host,
        }
    }
}

pub fn credentials_for(logins: &[RegistryLogin], reference: &str) -> Option<DockerCredentials> {
    let host = registry_of(reference);
    let login = logins.iter().find(|login| login.host.as_str() == host)?;
    Some(DockerCredentials {
        username: Some(login.username.clone()),
        password: Some(login.password.clone()),
        serveraddress: Some(login.key().to_owned()),
        ..Default::default()
    })
}

pub fn client_configuration(logins: &[RegistryLogin]) -> String {
    let registries: Map<String, Value> = logins
        .iter()
        .map(|login| {
            let auth = BASE64_STANDARD.encode(format!("{}:{}", login.username, login.password));
            (login.key().to_owned(), json!({ "auth": auth }))
        })
        .collect();
    json!({ "auths": registries }).to_string()
}

fn registry_of(reference: &str) -> &str {
    reference
        .split_once('/')
        .map(|(host, _)| host)
        .filter(|host| host.contains(['.', ':']) || *host == "localhost")
        .filter(|host| *host != "index.docker.io")
        .unwrap_or(DOCKER_HUB)
}

#[cfg(test)]
mod tests {
    use deply_core::{InvalidValue, RegistryHost};

    use super::{RegistryLogin, client_configuration, credentials_for};

    fn login(host: &str) -> Result<RegistryLogin, InvalidValue> {
        Ok(RegistryLogin {
            host: RegistryHost::try_from(host.to_owned())?,
            username: "user".to_owned(),
            password: "pass".to_owned(),
        })
    }

    #[test]
    fn a_password_goes_only_to_its_own_registry() -> Result<(), InvalidValue> {
        let logins = [login("ghcr.io")?, login("docker.io")?];
        let address = |reference| {
            credentials_for(&logins, reference).and_then(|credentials| credentials.serveraddress)
        };
        for reference in ["ghcr.io/me/app:1", "ghcr.io/me/app@sha256:00"] {
            assert_eq!(address(reference).as_deref(), Some("ghcr.io"));
        }
        for reference in [
            "redis",
            "me/app",
            "docker.io/me/app",
            "index.docker.io/me/app",
        ] {
            assert_eq!(
                address(reference).as_deref(),
                Some("https://index.docker.io/v1/")
            );
        }
        for reference in [
            "ghcr.io.evil.example/me/app",
            "ghcr.io:444/me/app",
            "localhost/app",
            "evil.example/ghcr.io/app",
        ] {
            assert_eq!(address(reference), None, "{reference}");
        }
        assert_eq!(
            client_configuration(&logins[..1]),
            r#"{"auths":{"ghcr.io":{"auth":"dXNlcjpwYXNz"}}}"#
        );
        Ok(())
    }
}

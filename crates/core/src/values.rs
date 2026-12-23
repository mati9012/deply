use std::{collections::BTreeSet, fmt, num::NonZeroU16};

use serde::{Deserialize, Serialize};

const MAX_ADDRESSES: usize = 20;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{0}")]
pub struct InvalidValue(&'static str);

impl InvalidValue {
    pub(crate) const fn new(message: &'static str) -> Self {
        Self(message)
    }
}

macro_rules! validated_text {
    ($name:ident, $is_valid:path, $message:literal) => {
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
        #[serde(try_from = "String", into = "String")]
        #[sqlx(transparent)]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidValue;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                if $is_valid(&value) {
                    Ok(Self(value))
                } else {
                    Err(InvalidValue($message))
                }
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

validated_text!(
    Slug,
    is_slug,
    "Use 1 to 40 lowercase letters, digits or hyphens, starting and ending with a letter or digit."
);
validated_text!(
    RepositoryName,
    is_repository_name,
    "Use a GitHub repository in the form owner/name."
);
validated_text!(
    BranchName,
    is_branch_name,
    "This is not a valid branch name."
);
validated_text!(
    HealthPath,
    is_health_path,
    "Use a path that starts with / and contains only letters, digits and - _ . / characters."
);
validated_text!(
    DomainName,
    is_domain_name,
    "Use a full lowercase domain such as www.example.com."
);
validated_text!(
    VariableName,
    is_variable_name,
    "Use letters, digits and underscores, starting with a letter or underscore. PORT is set in the settings."
);
validated_text!(
    VariableValue,
    is_variable_value,
    "Use at most 16384 bytes without null characters."
);
validated_text!(
    RegistrationCode,
    is_registration_code,
    "This is not a GitHub registration code."
);
validated_text!(
    RegistryHost,
    is_registry_host,
    "Use only the address of the registry, such as ghcr.io or docker.io."
);
validated_text!(
    ComposePath,
    is_compose_path,
    "Use a path of a .yml or .yaml file in the repository."
);
validated_text!(
    ServiceName,
    is_service_name,
    "Use the name of a service from the Compose file."
);
validated_text!(CommitSha, is_commit_sha, "This is not a full commit SHA.");
validated_text!(
    EmailAddress,
    is_email,
    "Enter a valid lowercase email address."
);

impl VariableName {
    #[must_use]
    pub fn database_url() -> Self {
        Self("DATABASE_URL".to_owned())
    }
}

fn is_slug(value: &str) -> bool {
    (1..=40).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !value.starts_with('-')
        && !value.ends_with('-')
}

fn is_repository_name(value: &str) -> bool {
    let Some((owner, name)) = value.split_once('/') else {
        return false;
    };
    is_repository_owner(owner)
        && (1..=100).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        && name != "."
        && name != ".."
        && !name.to_ascii_lowercase().ends_with(".git")
}

fn is_registration_code(value: &str) -> bool {
    (1..=200).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn is_repository_owner(owner: &str) -> bool {
    (1..=39).contains(&owner.len())
        && owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !owner.starts_with('-')
}

fn is_branch_name(value: &str) -> bool {
    (1..=200).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
        && !value.starts_with(['-', '/', '.'])
        && !value.ends_with(['/', '.'])
        && !value.contains("..")
        && !value.contains("//")
}

fn is_health_path(value: &str) -> bool {
    (1..=200).contains(&value.len())
        && value.starts_with('/')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
        && !value.contains("..")
        && !value.contains("//")
}

fn is_domain_name(value: &str) -> bool {
    let Some((_, suffix)) = value.rsplit_once('.') else {
        return false;
    };
    value.len() <= 253
        && value.split('.').all(is_label)
        && suffix.starts_with(|first: char| first.is_ascii_lowercase())
        && !matches!(suffix, "localhost" | "local" | "internal")
}

fn is_registry_host(value: &str) -> bool {
    let (name, port) = value
        .split_once(':')
        .map_or((value, None), |(name, port)| (name, Some(port)));
    value.len() <= 253
        && name.split('.').all(is_label)
        && port.is_none_or(|port| port.parse::<NonZeroU16>().is_ok())
        && (value.contains(['.', ':']) || value == "localhost")
        && value != "index.docker.io"
}

fn is_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

fn is_variable_name(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !value.starts_with(|first: char| first.is_ascii_digit())
        && value != "PORT"
}

fn is_variable_value(value: &str) -> bool {
    value.len() <= 16384 && !value.contains('\0')
}

fn is_compose_path(value: &str) -> bool {
    value.len() <= 200
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
        && !value.starts_with(['-', '/'])
        && !value.contains("..")
        && !value.contains("//")
        && value
            .strip_suffix(".yml")
            .or_else(|| value.strip_suffix(".yaml"))
            .is_some_and(|name| !name.is_empty() && !name.ends_with('/'))
}

fn is_service_name(value: &str) -> bool {
    (1..=63).contains(&value.len())
        && value.starts_with(|first: char| first.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn is_commit_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn is_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    value.len() <= 254
        && !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !byte.is_ascii_uppercase())
        && !domain.contains('@')
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum ApplicationSource {
    #[default]
    Dockerfile,
    Compose,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceAddress {
    pub service: ServiceName,
    pub port: NonZeroU16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<ServiceAddress>", into = "Vec<ServiceAddress>")]
pub struct ServiceAddresses(Vec<ServiceAddress>);

impl ServiceAddresses {
    pub fn iter(&self) -> std::slice::Iter<'_, ServiceAddress> {
        self.0.iter()
    }

    pub fn require(&self, service: &ServiceName) -> Result<(), InvalidValue> {
        if self.iter().any(|address| address.service == *service) {
            Ok(())
        } else {
            Err(InvalidValue(
                "Give this service an address in the settings first.",
            ))
        }
    }
}

impl TryFrom<Vec<ServiceAddress>> for ServiceAddresses {
    type Error = InvalidValue;

    fn try_from(addresses: Vec<ServiceAddress>) -> Result<Self, Self::Error> {
        let names: BTreeSet<String> = addresses
            .iter()
            .map(|address| address.service.as_str().to_lowercase())
            .collect();
        if names.len() == addresses.len() && addresses.len() <= MAX_ADDRESSES {
            Ok(Self(addresses))
        } else {
            Err(InvalidValue(
                "List each service once, up to 20 services with an address.",
            ))
        }
    }
}

impl From<ServiceAddresses> for Vec<ServiceAddress> {
    fn from(addresses: ServiceAddresses) -> Self {
        addresses.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceLimits {
    pub memory_mb: i32,
    pub cpu_millis: i32,
}

impl ResourceLimits {
    pub const DATABASE: Self = Self {
        memory_mb: 512,
        cpu_millis: 1000,
    };

    pub fn new(memory_mb: i32, cpu_millis: i32) -> Result<Self, InvalidValue> {
        if !(64..=65536).contains(&memory_mb) {
            return Err(InvalidValue("Memory must be between 64 and 65536 MB."));
        }
        if !(100..=64000).contains(&cpu_millis) {
            return Err(InvalidValue(
                "CPU must be between 100 and 64000 thousandths of a core.",
            ));
        }
        Ok(Self {
            memory_mb,
            cpu_millis,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_branch_name, is_compose_path, is_domain_name, is_email, is_health_path,
        is_registration_code, is_repository_name, is_service_name, is_slug, is_variable_name,
        is_variable_value,
    };

    #[test]
    fn accepts_ordinary_values() {
        assert!(is_slug("my-app"));
        assert!(is_repository_name("traefik/whoami"));
        assert!(is_repository_name("user/my_app.js"));
        assert!(is_branch_name("feature/new-login"));
        assert!(is_health_path("/health"));
        assert!(is_health_path("/"));
        assert!(is_email("owner@example.com"));
        assert!(is_variable_name("DATABASE_URL"));
        assert!(is_domain_name("shop.example.com"));
        assert!(is_domain_name("xn--bcher-kva.example"));
        assert!(is_variable_value("line\nline"));
        assert!(is_compose_path("deploy/docker-compose.prod.yml"));
        assert!(is_service_name("web_1"));
    }

    #[test]
    fn rejects_repositories_that_could_leave_github() {
        for value in [
            "https://github.com/a/b",
            "a/b/c",
            "../etc",
            "a/..",
            "a/b#main",
            "a/b?x=1",
            "a@evil.com/b",
            "a:b/c",
            "a/b.git",
            "a/b c",
            "",
        ] {
            assert!(!is_repository_name(value), "{value}");
        }
    }

    #[test]
    fn rejects_registration_codes_that_could_change_the_request() {
        assert!(is_registration_code(
            "a180b1a3d263c81bc6441d7b990bae27d4c10679"
        ));
        for value in ["", "a/b", "../user", "a?b", "a b", "a%2fb"] {
            assert!(!is_registration_code(value), "{value}");
        }
    }

    #[test]
    fn rejects_domains_that_cannot_have_a_certificate() {
        for value in [
            "",
            "example",
            "Example.com",
            "*.example.com",
            "example.com.",
            "a..com",
            "-a.com",
            "a-.com",
            "203.0.113.10",
            "web.shop.localhost",
            "x.candidate.deply.internal",
            "a.com:80",
            "a.com/x",
            "a.com\n",
        ] {
            assert!(!is_domain_name(value), "{value}");
        }
    }

    #[test]
    fn rejects_compose_paths_and_services_with_special_meaning() {
        for value in [
            "",
            ".yml",
            "a/.yaml",
            "../a.yml",
            "/etc/a.yml",
            "--a.yml",
            "a b.yml",
            "a.yml /etc",
            "*.yml",
            "a[b].yml",
            "a.json",
            "a\nb.yml",
        ] {
            assert!(!is_compose_path(value), "{value}");
        }
        for value in ["", "-a", "a b", "a/b", "a\n"] {
            assert!(!is_service_name(value), "{value}");
        }
    }

    #[test]
    fn rejects_unsafe_variables() {
        for value in ["", "PORT", "1A", "A=B", "A B", "A-B", "A\n"] {
            assert!(!is_variable_name(value), "{value}");
        }
        assert!(!is_variable_value("a\0b"));
    }

    #[test]
    fn rejects_injection_in_paths_branches_and_names() {
        for value in [
            "health",
            "/a b",
            "/a\r\nHost: x",
            "/../admin",
            "//evil.com",
            "/a?b",
        ] {
            assert!(!is_health_path(value), "{value}");
        }
        for value in ["--upload-pack=x", "a..b", "a b", "a\nb", "a:b", "/a"] {
            assert!(!is_branch_name(value), "{value}");
        }
        for value in ["-a", "a-", "A", "a.b", "a/b", ""] {
            assert!(!is_slug(value), "{value}");
        }
    }
}

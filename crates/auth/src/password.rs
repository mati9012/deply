use std::sync::Arc;

use argon2::{
    Argon2,
    password_hash::{PasswordHasher as _, PasswordVerifier as _, phc::PasswordHash},
};
use tokio::{sync::Semaphore, task::spawn_blocking};

const MIN_PASSWORD_CHARACTERS: usize = 12;
const MAX_PASSWORD_BYTES: usize = 256;
const MAX_CONCURRENT_HASHES: usize = 2;

#[derive(Debug, thiserror::Error)]
#[error("Use a password of at least 12 characters and at most 256 bytes.")]
pub struct InvalidPassword;

#[derive(Debug, thiserror::Error)]
#[error("password hashing failed")]
pub struct PasswordHashingFailed;

pub struct Password(String);

impl TryFrom<String> for Password {
    type Error = InvalidPassword;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > MAX_PASSWORD_BYTES || value.chars().count() < MIN_PASSWORD_CHARACTERS {
            return Err(InvalidPassword);
        }
        Ok(Self(value))
    }
}

#[derive(Clone)]
pub struct PasswordHasher {
    permits: Arc<Semaphore>,
    hash_for_unknown_users: Arc<str>,
}

impl PasswordHasher {
    pub fn new() -> Result<Self, PasswordHashingFailed> {
        Ok(Self {
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_HASHES)),
            hash_for_unknown_users: hash("no user has this password")?.into(),
        })
    }

    pub async fn hash(&self, password: Password) -> Result<String, PasswordHashingFailed> {
        self.run(move || hash(&password.0)).await?
    }

    pub async fn verify(
        &self,
        password: Password,
        stored_hash: Option<String>,
    ) -> Result<bool, PasswordHashingFailed> {
        let is_known_user = stored_hash.is_some();
        let expected = stored_hash.unwrap_or_else(|| self.hash_for_unknown_users.to_string());
        let matches = self.run(move || verify(&password.0, &expected)).await??;
        Ok(matches && is_known_user)
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, PasswordHashingFailed> {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| PasswordHashingFailed)?;
        spawn_blocking(move || {
            let result = work();
            drop(permit);
            result
        })
        .await
        .map_err(|_| PasswordHashingFailed)
    }
}

fn hash(password: &str) -> Result<String, PasswordHashingFailed> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|_| PasswordHashingFailed)
}

fn verify(password: &str, expected: &str) -> Result<bool, PasswordHashingFailed> {
    let expected = PasswordHash::new(expected).map_err(|_| PasswordHashingFailed)?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &expected)
        .is_ok())
}

#[cfg(test)]
mod tests {
    use super::{Password, hash, verify};

    #[test]
    fn hashes_with_argon2id_and_a_unique_salt() -> Result<(), super::PasswordHashingFailed> {
        let first = hash("correct horse battery")?;
        let second = hash("correct horse battery")?;
        assert!(first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert_ne!(first, second);
        assert!(verify("correct horse battery", &first)?);
        assert!(!verify("wrong horse battery", &first)?);
        Ok(())
    }

    #[test]
    fn enforces_password_length() {
        assert!(Password::try_from("short".to_owned()).is_err());
        assert!(Password::try_from("a".repeat(257)).is_err());
        assert!(Password::try_from("a".repeat(12)).is_ok());
    }
}

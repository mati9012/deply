use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};

const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;
const PASSWORD_BYTES: usize = 32;
const OWNER_ONLY_FILE: u32 = 0o600;
const OWNER_ONLY_DIRECTORY: u32 = 0o700;
const ACCESS_FOR_OTHERS: u32 = 0o077;

#[derive(Debug, thiserror::Error)]
pub enum SecretKeyError {
    #[error("the secret key file could not be used: {0}")]
    File(#[from] std::io::Error),
    #[error("the secret key file must be readable only by its owner; run chmod 600 on it")]
    ExposedFile,
    #[error("the secret key file is damaged; restore it from a backup")]
    DamagedFile,
    #[error("the secret key could not be generated")]
    Generation(#[from] getrandom::Error),
}

#[derive(Debug, thiserror::Error)]
#[error("the value could not be encrypted or decrypted with this key")]
pub struct SealingFailed;

#[derive(Clone)]
pub struct SecretKey {
    cipher: XChaCha20Poly1305,
}

impl SecretKey {
    pub fn load(path: &Path) -> Result<Option<Self>, SecretKeyError> {
        let file = match File::open(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if file.metadata()?.permissions().mode() & ACCESS_FOR_OTHERS != 0 {
            return Err(SecretKeyError::ExposedFile);
        }
        let mut stored = Vec::new();
        file.take(KEY_BYTES as u64 + 1).read_to_end(&mut stored)?;
        Self::from_bytes(&stored).map(Some)
    }

    pub fn create(path: &Path) -> Result<Self, SecretKeyError> {
        if let Some(directory) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(OWNER_ONLY_DIRECTORY)
                .create(directory)?;
        }
        let mut key = [0; KEY_BYTES];
        getrandom::fill(&mut key)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(OWNER_ONLY_FILE)
            .open(path)?;
        file.write_all(&key)?;
        file.sync_all()?;
        Self::from_bytes(&key)
    }

    pub fn seal(&self, context: &str, value: &[u8]) -> Result<Vec<u8>, SealingFailed> {
        let mut nonce = [0; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| SealingFailed)?;
        let encrypted = self
            .cipher
            .encrypt(&XNonce::from(nonce), payload(context, value))
            .map_err(|_| SealingFailed)?;
        Ok([&nonce[..], &encrypted].concat())
    }

    pub fn open(&self, context: &str, sealed: &[u8]) -> Result<Vec<u8>, SealingFailed> {
        let (nonce, encrypted) = sealed
            .split_first_chunk::<NONCE_BYTES>()
            .ok_or(SealingFailed)?;
        self.cipher
            .decrypt(&XNonce::from(*nonce), payload(context, encrypted))
            .map_err(|_| SealingFailed)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, SecretKeyError> {
        let cipher =
            XChaCha20Poly1305::new_from_slice(bytes).map_err(|_| SecretKeyError::DamagedFile)?;
        Ok(Self { cipher })
    }
}

pub fn generate_password() -> Result<String, SealingFailed> {
    let mut bytes = [0; PASSWORD_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| SealingFailed)?;
    Ok(hex::encode(bytes))
}

fn payload<'a>(context: &'a str, message: &'a [u8]) -> Payload<'a, 'a> {
    Payload {
        msg: message,
        aad: context.as_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::{SecretKey, SecretKeyError};
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
    use uuid::Uuid;

    fn key_path() -> PathBuf {
        std::env::temp_dir()
            .join(format!("deply-key-{}", Uuid::new_v4()))
            .join("secret.key")
    }

    #[test]
    fn values_open_only_with_the_same_key_and_context() -> Result<(), Box<dyn std::error::Error>> {
        let path = key_path();
        assert!(SecretKey::load(&path)?.is_none());
        let key = SecretKey::create(&path)?;
        let sealed = key.seal("app/TOKEN", b"value")?;
        assert_ne!(sealed, key.seal("app/TOKEN", b"value")?);
        let loaded = SecretKey::load(&path)?.ok_or("no key")?;
        assert_eq!(loaded.open("app/TOKEN", &sealed)?, b"value");
        assert!(loaded.open("app/OTHER", &sealed).is_err());
        let mut changed = sealed.clone();
        changed[30] ^= 1;
        assert!(loaded.open("app/TOKEN", &changed).is_err());
        assert!(loaded.open("app/TOKEN", b"short").is_err());

        let other = key_path();
        let other_key = SecretKey::create(&other)?;
        assert!(other_key.open("app/TOKEN", &sealed).is_err());
        for path in [path, other] {
            fs::remove_dir_all(path.parent().ok_or("no parent")?)?;
        }
        Ok(())
    }

    #[test]
    fn unsafe_key_files_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let path = key_path();
        SecretKey::create(&path)?;
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        assert!(SecretKey::create(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(matches!(
            SecretKey::load(&path),
            Err(SecretKeyError::ExposedFile)
        ));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        fs::write(&path, b"short")?;
        assert!(matches!(
            SecretKey::load(&path),
            Err(SecretKeyError::DamagedFile)
        ));
        fs::remove_dir_all(path.parent().ok_or("no parent")?)?;
        Ok(())
    }
}

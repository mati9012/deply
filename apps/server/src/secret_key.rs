use std::path::Path;

use anyhow::{Context, Result, bail};
use deply_database::Database;
use deply_secrets::SecretKey;

const CHECK_CONTEXT: &str = "key-check";

pub async fn load(database: &Database, path: &Path) -> Result<SecretKey> {
    let stored = SecretKey::load(path)?;
    let check = database.secret_key_check().await?;
    let Some(check) = check else {
        let key = match stored {
            Some(key) => key,
            None => SecretKey::create(path)
                .with_context(|| format!("could not create {}", path.display()))?,
        };
        database
            .save_secret_key_check(&key.seal(CHECK_CONTEXT, &[])?)
            .await?;
        return Ok(key);
    };
    let Some(key) = stored else {
        bail!(
            "the secret key {} is missing; restore it from a backup of this server",
            path.display()
        );
    };
    if key.open(CHECK_CONTEXT, &check).is_err() {
        bail!(
            "the secret key {} does not belong to this database",
            path.display()
        );
    }
    Ok(key)
}

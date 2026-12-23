use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use deply_core::{BackupId, DatabaseId};
use deply_database::{BackupRecord, DatabaseError};
use deply_runtime::{RuntimeError, database_service};
use deply_secrets::SealingFailed;
use tokio::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{
        AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, copy, duplex, empty, sink,
    },
    try_join,
};

use uuid::Uuid;

use crate::{DeploymentEngine, EnvironmentError, Event};

pub(crate) const FAILURE_DELAY: Duration = Duration::from_secs(10);
pub(crate) const CHUNK_BYTES: usize = 1024 * 1024;
const SEAL_BYTES: usize = 40;
const OWNER_ONLY_FILE: u32 = 0o600;
const OWNER_ONLY_DIRECTORY: u32 = 0o700;
const DUMP: [&str; 7] = [
    "pg_dump",
    "--username=backup",
    "--dbname=app",
    "--format=custom",
    "--lock-wait-timeout=60000",
    "--no-password",
    "--no-owner",
];
const LOAD: [&str; 6] = [
    "pg_restore",
    "--username=app",
    "--dbname=app_restored",
    "--no-owner",
    "--no-password",
    "--exit-on-error",
];
const PREPARE_RESTORE: &str = "
DROP DATABASE IF EXISTS app_restored WITH (FORCE);
CREATE DATABASE app_restored OWNER app TEMPLATE template0;
REVOKE ALL ON DATABASE app_restored FROM PUBLIC;
";
const BLOCK_APPLICATIONS: &str = "
ALTER ROLE app CONNECTION LIMIT 0;
SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity WHERE usename = 'app';
";
const SWITCH: &str = "
BEGIN;
ALTER DATABASE app RENAME TO app_previous;
ALTER DATABASE app_restored RENAME TO app;
COMMIT;
";

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Sealing(#[from] SealingFailed),
    #[error(transparent)]
    Environment(#[from] EnvironmentError),
    #[error("the backup file could not be read or written")]
    File(#[from] io::Error),
}

impl DeploymentEngine {
    pub(crate) async fn run_backup(&self, backup: &BackupRecord) -> Result<(), BackupError> {
        let id = backup.database_id;
        self.database_changed(id);
        let size = self.create_backup(backup).await;
        self.database
            .finish_backup(backup.id, size.as_ref().ok().copied())
            .await?;
        self.database_changed(id);
        size?;
        for expired in self.database.list_expired_backups(id).await? {
            self.delete_backup_file(id.0, expired).await?;
            self.database.forget_backup(expired).await?;
        }
        Ok(())
    }

    async fn create_backup(&self, backup: &BackupRecord) -> Result<i64, BackupError> {
        let service = database_service(backup.database_id);
        let (mut writer, reader) = duplex(CHUNK_BYTES);
        let dump = async move {
            self.runtime
                .execute(&service, &DUMP, &mut empty(), &mut writer)
                .await?;
            Ok(())
        };
        self.write_backup(backup.database_id.0, backup.id, reader, dump)
            .await
    }

    pub(crate) async fn delete_backup_file(
        &self,
        owner: Uuid,
        id: BackupId,
    ) -> Result<(), BackupError> {
        match fs::remove_file(self.backup_file(owner, id)).await {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    pub(crate) async fn delete_backup_files(&self, owner: Uuid) -> io::Result<()> {
        match fs::remove_dir_all(self.backup_directory.join(owner.to_string())).await {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    pub(crate) async fn write_backup(
        &self,
        owner: Uuid,
        id: BackupId,
        reader: DuplexStream,
        dump: impl Future<Output = Result<(), BackupError>> + Send,
    ) -> Result<i64, BackupError> {
        let path = self.backup_file(owner, id);
        let unfinished = path.with_extension("partial");
        let written = self.write_encrypted(id, &unfinished, reader, dump).await;
        if written.is_ok() {
            fs::rename(&unfinished, &path).await?;
        } else {
            fs::remove_file(&unfinished).await.ok();
        }
        written
    }

    async fn write_encrypted(
        &self,
        id: BackupId,
        path: &Path,
        mut reader: DuplexStream,
        dump: impl Future<Output = Result<(), BackupError>> + Send,
    ) -> Result<i64, BackupError> {
        if let Some(directory) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(OWNER_ONLY_DIRECTORY)
                .create(directory)
                .await?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(OWNER_ONLY_FILE)
            .open(path)
            .await?;
        let ((), size) = try_join!(dump, self.encrypt(id, &mut reader, &mut file))?;
        file.sync_all().await?;
        Ok(size)
    }

    pub(crate) async fn restore_backup(
        &self,
        id: DatabaseId,
        backup_id: BackupId,
    ) -> Result<(), BackupError> {
        self.decrypt(id.0, backup_id, &mut sink()).await?;
        self.administer(id, PREPARE_RESTORE).await?;
        let service = database_service(id);
        let (mut writer, mut reader) = duplex(CHUNK_BYTES);
        let read = async move {
            self.decrypt(id.0, backup_id, &mut writer).await?;
            Ok::<_, BackupError>(())
        };
        let load = async {
            self.runtime
                .execute(&service, &LOAD, &mut reader, &mut sink())
                .await?;
            copy(&mut reader, &mut sink()).await?;
            Ok(())
        };
        try_join!(read, load)?;
        self.administer(id, BLOCK_APPLICATIONS).await?;
        let current = self.database.backup_before_restore(id).await?;
        self.run_backup(&current).await?;
        self.administer(id, SWITCH).await
    }

    async fn encrypt(
        &self,
        id: BackupId,
        reader: &mut (impl AsyncRead + Unpin),
        file: &mut File,
    ) -> Result<i64, BackupError> {
        let mut size = 0;
        for position in 0_u64.. {
            let chunk = read_chunk(reader, CHUNK_BYTES).await?;
            let sealed = self.secret_key.seal(&chunk_context(id, position), &chunk)?;
            file.write_all(&sealed).await?;
            size += sealed.len() as i64;
            if chunk.len() < CHUNK_BYTES {
                break;
            }
        }
        Ok(size)
    }

    pub(crate) async fn decrypt(
        &self,
        owner: Uuid,
        id: BackupId,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> Result<(), BackupError> {
        let file = File::open(self.backup_file(owner, id)).await?;
        self.decrypt_file(file, id, writer).await
    }

    pub async fn download_backup(
        self: &Arc<Self>,
        owner: Uuid,
        id: BackupId,
    ) -> Result<(DuplexStream, u64), BackupError> {
        let file = File::open(self.backup_file(owner, id)).await?;
        let size = plain_size(file.metadata().await?.len());
        let (mut writer, reader) = duplex(CHUNK_BYTES);
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = engine.decrypt_file(file, id, &mut writer).await {
                tracing::warn!(backup = %id, ?error, "a backup was not fully downloaded");
            }
        });
        Ok((reader, size))
    }

    async fn decrypt_file(
        &self,
        mut file: File,
        id: BackupId,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> Result<(), BackupError> {
        for position in 0_u64.. {
            let sealed = read_chunk(&mut file, CHUNK_BYTES + SEAL_BYTES).await?;
            let chunk = self
                .secret_key
                .open(&chunk_context(id, position), &sealed)?;
            writer.write_all(&chunk).await?;
            if chunk.len() < CHUNK_BYTES {
                break;
            }
        }
        Ok(())
    }

    fn backup_file(&self, owner: Uuid, id: BackupId) -> PathBuf {
        self.backup_directory
            .join(owner.to_string())
            .join(format!("{id}.backup"))
    }

    pub(crate) fn database_changed(&self, database_id: DatabaseId) {
        self.events.publish(Event::DatabaseChanged { database_id });
    }
}

async fn read_chunk(reader: &mut (impl AsyncRead + Unpin), size: usize) -> io::Result<Vec<u8>> {
    let mut chunk = Vec::with_capacity(size);
    reader.take(size as u64).read_to_end(&mut chunk).await?;
    Ok(chunk)
}

fn plain_size(sealed: u64) -> u64 {
    let chunks = sealed / (CHUNK_BYTES + SEAL_BYTES) as u64 + 1;
    sealed.saturating_sub(chunks * SEAL_BYTES as u64)
}

fn chunk_context(id: BackupId, position: u64) -> String {
    format!("backup/{id}/{position}")
}

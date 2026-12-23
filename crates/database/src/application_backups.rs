use std::net::IpAddr;

use deply_core::{ApplicationId, BackupId, UserId};
use sqlx::PgConnection;

use crate::{
    ApplicationBackupRecord, ApplicationRestoreRecord, AuditEntry, AuditResult, BackupKind,
    Database, DatabaseError, audit::insert_audit,
};

const KEPT_BACKUPS: i64 = 7;

impl Database {
    pub async fn list_application_backups(
        &self,
        id: ApplicationId,
    ) -> Result<Vec<ApplicationBackupRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT * FROM application_backups WHERE application_id = $1 ORDER BY created_at DESC",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn find_application_backup(
        &self,
        application_id: ApplicationId,
        id: BackupId,
    ) -> Result<ApplicationBackupRecord, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT * FROM application_backups
             WHERE application_id = $1 AND id = $2 AND size_bytes IS NOT NULL",
        )
        .bind(application_id)
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn find_application_restore(
        &self,
        id: ApplicationId,
    ) -> Result<Option<ApplicationRestoreRecord>, DatabaseError> {
        Ok(
            sqlx::query_as("SELECT * FROM application_restores WHERE application_id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn list_application_restores(
        &self,
    ) -> Result<Vec<ApplicationRestoreRecord>, DatabaseError> {
        Ok(
            sqlx::query_as("SELECT * FROM application_restores WHERE NOT is_failed")
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn request_application_backup(
        &self,
        id: ApplicationId,
        volumes: &[String],
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        lock_idle_application(&mut transaction, id).await?;
        sqlx::query("DELETE FROM application_restores WHERE application_id = $1")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "INSERT INTO application_backups (id, application_id, kind, volumes)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(BackupId::generate())
        .bind(id)
        .bind(BackupKind::Manual)
        .bind(volumes)
        .execute(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "application_backup.create",
                resource: &id.to_string(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn request_application_restore(
        &self,
        id: ApplicationId,
        backup_id: BackupId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        lock_idle_application(&mut transaction, id).await?;
        sqlx::query("DELETE FROM application_restores WHERE application_id = $1")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        let requested = sqlx::query(
            "INSERT INTO application_restores (application_id, backup_id)
             SELECT application_id, id FROM application_backups
             WHERE application_id = $1 AND id = $2 AND size_bytes IS NOT NULL",
        )
        .bind(id)
        .bind(backup_id)
        .execute(&mut *transaction)
        .await?;
        if requested.rows_affected() == 0 {
            return Err(DatabaseError::NotFound);
        }
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "application_backup.restore",
                resource: &format!("{id}/{backup_id}"),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn next_application_backup(
        &self,
    ) -> Result<Option<ApplicationBackupRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT * FROM application_backups WHERE finished_at IS NULL AND kind = $1
             ORDER BY created_at LIMIT 1",
        )
        .bind(BackupKind::Manual)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn application_backup_before_restore(
        &self,
        id: ApplicationId,
        volumes: &[String],
    ) -> Result<ApplicationBackupRecord, DatabaseError> {
        Ok(sqlx::query_as(
            "INSERT INTO application_backups (id, application_id, kind, volumes)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (application_id, kind) WHERE finished_at IS NULL
                 DO UPDATE SET volumes = EXCLUDED.volumes
             RETURNING *",
        )
        .bind(BackupId::generate())
        .bind(id)
        .bind(BackupKind::BeforeRestore)
        .bind(volumes)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn finish_application_backup(
        &self,
        id: BackupId,
        size_bytes: Option<i64>,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE application_backups SET finished_at = now(), size_bytes = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(size_bytes)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn save_safety_backup(
        &self,
        application_id: ApplicationId,
        id: BackupId,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE application_restores SET safety_backup_id = $2 WHERE application_id = $1",
        )
        .bind(application_id)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn finish_application_restore(
        &self,
        id: ApplicationId,
        is_failed: bool,
    ) -> Result<(), DatabaseError> {
        let statement = if is_failed {
            "UPDATE application_restores SET is_failed = TRUE WHERE application_id = $1"
        } else {
            "DELETE FROM application_restores WHERE application_id = $1"
        };
        sqlx::query(statement).bind(id).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn list_expired_application_backups(
        &self,
        id: ApplicationId,
    ) -> Result<Vec<BackupId>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM (
                 SELECT id, row_number() OVER (
                     PARTITION BY kind, size_bytes IS NULL ORDER BY created_at DESC
                 ) AS position
                 FROM application_backups
                 WHERE application_id = $1 AND finished_at IS NOT NULL
             ) AS ranked
             WHERE position > $2
                 AND NOT EXISTS (
                     SELECT 1 FROM application_restores AS restores
                     WHERE NOT restores.is_failed
                         AND ranked.id IN (restores.backup_id, restores.safety_backup_id)
                 )",
        )
        .bind(id)
        .bind(KEPT_BACKUPS)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn forget_application_backup(&self, id: BackupId) -> Result<(), DatabaseError> {
        sqlx::query("DELETE FROM application_backups WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn record_download(
        &self,
        resource: &str,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        self.record_audit(AuditEntry {
            user_id: Some(user_id),
            action: "backup.download",
            resource,
            ip,
            result: AuditResult::Success,
        })
        .await
    }
}

async fn lock_idle_application(
    connection: &mut PgConnection,
    id: ApplicationId,
) -> Result<(), DatabaseError> {
    sqlx::query("SELECT id FROM applications WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_one(&mut *connection)
        .await?;
    require_no_data_task(connection, id).await
}

pub async fn require_no_data_task(
    connection: &mut PgConnection,
    id: ApplicationId,
) -> Result<(), DatabaseError> {
    let is_busy: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM application_backups WHERE application_id = $1 AND finished_at IS NULL
         ) OR EXISTS (
             SELECT 1 FROM application_restores WHERE application_id = $1 AND NOT is_failed
         )",
    )
    .bind(id)
    .fetch_one(connection)
    .await?;
    if is_busy {
        return Err(DatabaseError::ApplicationBusy);
    }
    Ok(())
}

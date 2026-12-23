use std::net::IpAddr;

use deply_core::{ApplicationId, BackupId, DatabaseId, ProjectId, Slug, UserId, VariableName};
use sqlx::{Postgres, Transaction};

use crate::{
    AuditEntry, AuditResult, BackupKind, BackupRecord, Database, DatabaseError, DatabaseRecord,
    audit::insert_audit,
    control::delete_empty_project,
    environment::{StoredValue, change_revision, insert_entry},
};

const KEPT_BACKUPS: i64 = 7;

pub struct DatabaseLock {
    transaction: Transaction<'static, Postgres>,
    id: DatabaseId,
}

impl DatabaseLock {
    pub async fn delete(mut self, user_id: UserId, ip: IpAddr) -> Result<(), DatabaseError> {
        sqlx::query("DELETE FROM backups WHERE database_id = $1")
            .bind(self.id)
            .execute(&mut *self.transaction)
            .await?;
        let project_id =
            sqlx::query_scalar("DELETE FROM databases WHERE id = $1 RETURNING project_id")
                .bind(self.id)
                .fetch_one(&mut *self.transaction)
                .await?;
        delete_empty_project(&mut self.transaction, project_id).await?;
        let resource = self.id.to_string();
        commit(self.transaction, "database.delete", &resource, user_id, ip).await
    }
}

pub struct NewDatabase<'a> {
    pub id: DatabaseId,
    pub project_id: ProjectId,
    pub name: &'a Slug,
    pub sealed_password: &'a [u8],
}

impl Database {
    pub async fn create_database(
        &self,
        database: NewDatabase<'_>,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<DatabaseRecord, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO databases (id, project_id, name, sealed_password)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(database.id)
        .bind(database.project_id)
        .bind(database.name)
        .bind(database.sealed_password)
        .execute(&mut *transaction)
        .await?;
        let resource = database.id.to_string();
        commit(transaction, "database.create", &resource, user_id, ip).await?;
        self.find_database(database.id).await
    }

    pub async fn list_databases(&self) -> Result<Vec<DatabaseRecord>, DatabaseError> {
        self.databases(None).await
    }

    pub async fn find_database(&self, id: DatabaseId) -> Result<DatabaseRecord, DatabaseError> {
        self.databases(Some(id))
            .await?
            .pop()
            .ok_or(DatabaseError::NotFound)
    }

    async fn databases(
        &self,
        only: Option<DatabaseId>,
    ) -> Result<Vec<DatabaseRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT databases.*, projects.name AS project_name
             FROM databases JOIN projects ON projects.id = databases.project_id
             WHERE $1 IS NULL OR databases.id = $1
             ORDER BY projects.name, databases.name",
        )
        .bind(only)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn lock_unused_database(
        &self,
        id: DatabaseId,
    ) -> Result<DatabaseLock, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("SELECT id FROM databases WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *transaction)
            .await?;
        let (is_connected, is_busy): (bool, bool) = sqlx::query_as(
            "SELECT EXISTS (SELECT FROM environment_entries WHERE database_id = $1),
                    EXISTS (SELECT FROM backups WHERE database_id = $1 AND finished_at IS NULL)
                        OR EXISTS (
                            SELECT FROM databases
                            WHERE id = $1 AND restoring_backup_id IS NOT NULL
                        )",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
        if is_connected {
            return Err(DatabaseError::DatabaseConnected);
        }
        if is_busy {
            return Err(DatabaseError::DatabaseBusy);
        }
        Ok(DatabaseLock { transaction, id })
    }

    pub async fn database_password(&self, id: DatabaseId) -> Result<Vec<u8>, DatabaseError> {
        Ok(
            sqlx::query_scalar("SELECT sealed_password FROM databases WHERE id = $1")
                .bind(id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn mark_database_ready(&self, id: DatabaseId) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE databases SET ready_at = now() WHERE id = $1 AND ready_at IS NULL")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_connected_applications(
        &self,
        id: DatabaseId,
    ) -> Result<Vec<ApplicationId>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT application_id FROM environment_entries WHERE database_id = $1",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn connect_database(
        &self,
        id: DatabaseId,
        application_id: ApplicationId,
        sealed_url: &[u8],
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        change_revision(&mut transaction, application_id).await?;
        let is_new = insert_entry(
            &mut transaction,
            application_id,
            &VariableName::database_url(),
            StoredValue::Sealed(sealed_url),
            Some(id),
        )
        .await?;
        if !is_new {
            return Err(DatabaseError::VariableTaken);
        }
        let resource = format!("{id}/{application_id}");
        commit(transaction, "database.connect", &resource, user_id, ip).await
    }

    pub async fn disconnect_database(
        &self,
        id: DatabaseId,
        application_id: ApplicationId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        change_revision(&mut transaction, application_id).await?;
        let removed = sqlx::query(
            "DELETE FROM environment_entries WHERE application_id = $1 AND database_id = $2",
        )
        .bind(application_id)
        .bind(id)
        .execute(&mut *transaction)
        .await?;
        if removed.rows_affected() == 0 {
            return Err(DatabaseError::NotFound);
        }
        let resource = format!("{id}/{application_id}");
        commit(transaction, "database.disconnect", &resource, user_id, ip).await
    }

    pub async fn list_backups(&self, id: DatabaseId) -> Result<Vec<BackupRecord>, DatabaseError> {
        Ok(
            sqlx::query_as("SELECT * FROM backups WHERE database_id = $1 ORDER BY created_at DESC")
                .bind(id)
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn find_backup(
        &self,
        database_id: DatabaseId,
        id: BackupId,
    ) -> Result<BackupRecord, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT * FROM backups
             WHERE database_id = $1 AND id = $2 AND size_bytes IS NOT NULL",
        )
        .bind(database_id)
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn request_backup(
        &self,
        id: DatabaseId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO backups (id, database_id, kind) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(BackupId::generate())
        .bind(id)
        .bind(BackupKind::Manual)
        .execute(&mut *transaction)
        .await?;
        sqlx::query("UPDATE databases SET is_restore_failed = FALSE WHERE id = $1")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        commit(transaction, "backup.create", &id.to_string(), user_id, ip).await
    }

    pub async fn backup_before_restore(
        &self,
        id: DatabaseId,
    ) -> Result<BackupRecord, DatabaseError> {
        sqlx::query(
            "INSERT INTO backups (id, database_id, kind) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(BackupId::generate())
        .bind(id)
        .bind(BackupKind::BeforeRestore)
        .execute(&self.pool)
        .await?;
        Ok(sqlx::query_as(
            "SELECT * FROM backups
             WHERE database_id = $1 AND kind = $2 AND finished_at IS NULL",
        )
        .bind(id)
        .bind(BackupKind::BeforeRestore)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn schedule_daily_backups(&self) -> Result<Vec<DatabaseId>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "WITH schedule AS (
                 SELECT date_trunc('day', now() - INTERVAL '3 hours', 'UTC')
                     + INTERVAL '3 hours' AS latest
             )
             INSERT INTO backups (id, database_id, kind)
             SELECT gen_random_uuid(), databases.id, $1
             FROM databases CROSS JOIN schedule
             WHERE databases.ready_at < schedule.latest
                 AND NOT EXISTS (
                     SELECT 1 FROM backups
                     WHERE backups.database_id = databases.id AND backups.kind = $1
                         AND backups.created_at >= schedule.latest
                         AND (
                             backups.size_bytes IS NOT NULL
                             OR backups.created_at > now() - INTERVAL '1 hour'
                         )
                 )
             ON CONFLICT DO NOTHING
             RETURNING database_id",
        )
        .bind(BackupKind::Daily)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn next_backup(&self) -> Result<Option<BackupRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT * FROM backups WHERE finished_at IS NULL AND kind <> $1
             ORDER BY created_at LIMIT 1",
        )
        .bind(BackupKind::BeforeRestore)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn finish_backup(
        &self,
        id: BackupId,
        size_bytes: Option<i64>,
    ) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE backups SET finished_at = now(), size_bytes = $2 WHERE id = $1")
            .bind(id)
            .bind(size_bytes)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_expired_backups(
        &self,
        id: DatabaseId,
    ) -> Result<Vec<BackupId>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM (
                 SELECT id, row_number() OVER (
                     PARTITION BY kind, size_bytes IS NULL ORDER BY created_at DESC
                 ) AS position
                 FROM backups WHERE database_id = $1 AND finished_at IS NOT NULL
             ) AS ranked
             WHERE position > $2
                 AND id NOT IN (
                     SELECT restoring_backup_id FROM databases
                     WHERE restoring_backup_id IS NOT NULL
                 )",
        )
        .bind(id)
        .bind(KEPT_BACKUPS)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn forget_backup(&self, id: BackupId) -> Result<(), DatabaseError> {
        sqlx::query("DELETE FROM backups WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn request_backup_restore(
        &self,
        id: DatabaseId,
        backup_id: BackupId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let restoring: Option<BackupId> = sqlx::query_scalar(
            "SELECT restoring_backup_id FROM databases WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
        if restoring.is_some() {
            return Err(DatabaseError::DatabaseBusy);
        }
        sqlx::query(
            "UPDATE databases SET restoring_backup_id = backups.id, is_restore_failed = FALSE
             FROM backups
             WHERE databases.id = $1 AND backups.id = $2
                 AND backups.database_id = databases.id AND backups.size_bytes IS NOT NULL
             RETURNING databases.id",
        )
        .bind(id)
        .bind(backup_id)
        .fetch_one(&mut *transaction)
        .await?;
        let resource = format!("{id}/{backup_id}");
        commit(transaction, "backup.restore", &resource, user_id, ip).await
    }

    pub async fn finish_restore(
        &self,
        id: DatabaseId,
        is_failed: bool,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE databases SET restoring_backup_id = NULL, is_restore_failed = $2
             WHERE id = $1",
        )
        .bind(id)
        .bind(is_failed)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

async fn commit(
    mut transaction: Transaction<'_, Postgres>,
    action: &'static str,
    resource: &str,
    user_id: UserId,
    ip: IpAddr,
) -> Result<(), DatabaseError> {
    insert_audit(
        &mut *transaction,
        AuditEntry {
            user_id: Some(user_id),
            action,
            resource,
            ip,
            result: AuditResult::Success,
        },
    )
    .await?;
    transaction.commit().await?;
    Ok(())
}

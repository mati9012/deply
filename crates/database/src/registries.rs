use std::net::IpAddr;

use deply_core::{RegistryHost, RegistryId, UserId};

use crate::{
    AuditEntry, AuditResult, Database, DatabaseError, RegistryRecord, audit::insert_audit,
};

impl Database {
    pub async fn list_registries(&self) -> Result<Vec<RegistryRecord>, DatabaseError> {
        Ok(sqlx::query_as("SELECT * FROM registries ORDER BY host")
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn save_registry(
        &self,
        host: &RegistryHost,
        username: &str,
        sealed_password: &[u8],
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<RegistryRecord, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let registry = sqlx::query_as(
            "INSERT INTO registries (id, host, username, sealed_password)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (host) DO UPDATE
             SET username = excluded.username, sealed_password = excluded.sealed_password
             RETURNING *",
        )
        .bind(RegistryId::generate())
        .bind(host)
        .bind(username)
        .bind(sealed_password)
        .fetch_one(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "registry.save",
                resource: host.as_str(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(registry)
    }

    pub async fn remove_registry(
        &self,
        id: RegistryId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let host: RegistryHost =
            sqlx::query_scalar("DELETE FROM registries WHERE id = $1 RETURNING host")
                .bind(id)
                .fetch_one(&mut *transaction)
                .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "registry.remove",
                resource: host.as_str(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }
}

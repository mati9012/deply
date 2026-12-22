use std::net::IpAddr;

use deply_core::{ApplicationId, DeploymentId, UserId, VariableName};

use crate::{
    AuditEntry, AuditResult, Database, DatabaseError, EnvironmentEntry, audit::insert_audit,
};

const MAX_ENTRIES: i64 = 100;

pub enum StoredValue<'a> {
    Plain(&'a str),
    Sealed(&'a [u8]),
}

impl Database {
    pub async fn secret_key_check(&self) -> Result<Option<Vec<u8>>, DatabaseError> {
        Ok(
            sqlx::query_scalar("SELECT sealed_value FROM secret_key_checks")
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn save_secret_key_check(&self, sealed: &[u8]) -> Result<(), DatabaseError> {
        sqlx::query("INSERT INTO secret_key_checks (sealed_value) VALUES ($1)")
            .bind(sealed)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_environment(
        &self,
        id: ApplicationId,
    ) -> Result<(i32, Vec<EnvironmentEntry>), DatabaseError> {
        let revision =
            sqlx::query_scalar("SELECT environment_revision FROM applications WHERE id = $1")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
        let entries = sqlx::query_as(
            "SELECT name, value, sealed_value, updated_at FROM environment_entries
             WHERE application_id = $1 ORDER BY name",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok((revision, entries))
    }

    pub async fn live_environment_revision(
        &self,
        id: ApplicationId,
    ) -> Result<Option<i32>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT deployments.environment_revision FROM applications
             JOIN deployments ON deployments.id = applications.live_deployment_id
             WHERE applications.id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn save_environment_revision(
        &self,
        id: DeploymentId,
        revision: i32,
    ) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE deployments SET environment_revision = $2 WHERE id = $1")
            .bind(id)
            .bind(revision)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_environment_entry(
        &self,
        id: ApplicationId,
        name: &VariableName,
        value: StoredValue<'_>,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let (plain, sealed) = match value {
            StoredValue::Plain(value) => (Some(value), None),
            StoredValue::Sealed(value) => (None, Some(value)),
        };
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "UPDATE applications SET environment_revision = environment_revision + 1
             WHERE id = $1 RETURNING id",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO environment_entries (application_id, name, value, sealed_value)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (application_id, name) DO UPDATE
             SET value = $3, sealed_value = $4, updated_at = now()",
        )
        .bind(id)
        .bind(name)
        .bind(plain)
        .bind(sealed)
        .execute(&mut *transaction)
        .await?;
        let entries: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM environment_entries WHERE application_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
        if entries > MAX_ENTRIES {
            return Err(DatabaseError::TooManyVariables);
        }
        insert_audit(
            &mut *transaction,
            entry("environment.set", &format!("{id}/{name}"), user_id, ip),
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn remove_environment_entry(
        &self,
        id: ApplicationId,
        name: &VariableName,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let removed =
            sqlx::query("DELETE FROM environment_entries WHERE application_id = $1 AND name = $2")
                .bind(id)
                .bind(name)
                .execute(&mut *transaction)
                .await?;
        if removed.rows_affected() == 0 {
            return Err(DatabaseError::NotFound);
        }
        sqlx::query(
            "UPDATE applications SET environment_revision = environment_revision + 1
             WHERE id = $1",
        )
        .bind(id)
        .execute(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            entry("environment.remove", &format!("{id}/{name}"), user_id, ip),
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}

fn entry<'a>(
    action: &'static str,
    resource: &'a str,
    user_id: UserId,
    ip: IpAddr,
) -> AuditEntry<'a> {
    AuditEntry {
        user_id: Some(user_id),
        action,
        resource,
        ip,
        result: AuditResult::Success,
    }
}

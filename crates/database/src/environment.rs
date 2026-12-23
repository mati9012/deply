use std::net::IpAddr;

use deply_core::{ApplicationId, DatabaseId, DeploymentId, UserId, VariableName};
use sqlx::{Postgres, Transaction};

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
            "SELECT environment_entries.*, databases.name AS database_name
             FROM environment_entries
             LEFT JOIN databases ON databases.id = environment_entries.database_id
             WHERE application_id = $1 ORDER BY environment_entries.name",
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
        let mut transaction = self.pool.begin().await?;
        change_revision(&mut transaction, id).await?;
        withdraw_owner_control(&mut transaction, id, user_id).await?;
        if remove_entry(&mut transaction, id, name).await? == Removal::Managed {
            return Err(DatabaseError::ManagedVariable);
        }
        insert_entry(&mut transaction, id, name, value, None).await?;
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
        change_revision(&mut transaction, id).await?;
        withdraw_owner_control(&mut transaction, id, user_id).await?;
        match remove_entry(&mut transaction, id, name).await? {
            Removal::Removed => {}
            Removal::Managed => return Err(DatabaseError::ManagedVariable),
            Removal::Missing => return Err(DatabaseError::NotFound),
        }
        insert_audit(
            &mut *transaction,
            entry("environment.remove", &format!("{id}/{name}"), user_id, ip),
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
enum Removal {
    Removed,
    Managed,
    Missing,
}

async fn remove_entry(
    transaction: &mut Transaction<'_, Postgres>,
    id: ApplicationId,
    name: &VariableName,
) -> Result<Removal, DatabaseError> {
    let is_managed: Option<bool> = sqlx::query_scalar(
        "SELECT database_id IS NOT NULL FROM environment_entries
         WHERE application_id = $1 AND name = $2",
    )
    .bind(id)
    .bind(name)
    .fetch_optional(&mut **transaction)
    .await?;
    match is_managed {
        None => return Ok(Removal::Missing),
        Some(true) => return Ok(Removal::Managed),
        Some(false) => {}
    }
    sqlx::query("DELETE FROM environment_entries WHERE application_id = $1 AND name = $2")
        .bind(id)
        .bind(name)
        .execute(&mut **transaction)
        .await?;
    Ok(Removal::Removed)
}

pub(crate) async fn insert_entry(
    transaction: &mut Transaction<'_, Postgres>,
    id: ApplicationId,
    name: &VariableName,
    value: StoredValue<'_>,
    database_id: Option<DatabaseId>,
) -> Result<bool, DatabaseError> {
    let (plain, sealed) = match value {
        StoredValue::Plain(value) => (Some(value), None),
        StoredValue::Sealed(value) => (None, Some(value)),
    };
    let inserted = sqlx::query(
        "INSERT INTO environment_entries (application_id, name, value, sealed_value, database_id)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(name)
    .bind(plain)
    .bind(sealed)
    .bind(database_id)
    .execute(&mut **transaction)
    .await?;
    let entries: i64 =
        sqlx::query_scalar("SELECT count(*) FROM environment_entries WHERE application_id = $1")
            .bind(id)
            .fetch_one(&mut **transaction)
            .await?;
    if entries > MAX_ENTRIES {
        return Err(DatabaseError::TooManyVariables);
    }
    Ok(inserted.rows_affected() == 1)
}

pub(crate) async fn change_revision(
    transaction: &mut Transaction<'_, Postgres>,
    id: ApplicationId,
) -> Result<(), DatabaseError> {
    sqlx::query(
        "UPDATE applications SET environment_revision = environment_revision + 1
         WHERE id = $1 RETURNING id",
    )
    .bind(id)
    .fetch_one(&mut **transaction)
    .await?;
    Ok(())
}

async fn withdraw_owner_control(
    transaction: &mut Transaction<'_, Postgres>,
    id: ApplicationId,
    user_id: UserId,
) -> Result<(), DatabaseError> {
    sqlx::query(
        "UPDATE applications SET is_owner_controlled = FALSE
         WHERE id = $1 AND NOT EXISTS (SELECT FROM users WHERE id = $2 AND role = 'owner')",
    )
    .bind(id)
    .bind(user_id)
    .execute(&mut **transaction)
    .await?;
    Ok(())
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

use std::net::IpAddr;

use deply_core::{EmailAddress, UserId};

use crate::{AccountRecord, AuditEntry, AuditResult, Database, DatabaseError, audit::insert_audit};

impl Database {
    pub async fn list_accounts(&self) -> Result<Vec<AccountRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT id, email, role = 'owner' AS is_owner,
                    sealed_two_factor_secret IS NOT NULL AS has_two_factor, created_at
             FROM users ORDER BY created_at",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn create_account(
        &self,
        email: &EmailAddress,
        password_hash: &str,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let id = UserId::generate();
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO users (id, email, password_hash, role) VALUES ($1, $2, $3, 'member')",
        )
        .bind(id)
        .bind(email)
        .bind(password_hash)
        .execute(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "account.create",
                resource: &format!("{id}/{email}"),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn remove_account(
        &self,
        id: UserId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let email: String = sqlx::query_scalar(
            "DELETE FROM users WHERE id = $1 AND role = 'member' RETURNING email",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "account.remove",
                resource: &format!("{id}/{email}"),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }
}

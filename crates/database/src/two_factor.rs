use std::net::{IpAddr, Ipv4Addr};

use deply_core::UserId;

use crate::{AuditEntry, AuditResult, Database, DatabaseError, audit::insert_audit};

impl Database {
    pub async fn save_pending_two_factor(
        &self,
        user_id: UserId,
        sealed_secret: &[u8],
    ) -> Result<(), DatabaseError> {
        let saved = sqlx::query(
            "UPDATE users SET pending_two_factor_secret = $2
             WHERE id = $1 AND sealed_two_factor_secret IS NULL",
        )
        .bind(user_id)
        .bind(sealed_secret)
        .execute(&self.pool)
        .await?;
        if saved.rows_affected() == 1 {
            Ok(())
        } else {
            Err(DatabaseError::AlreadyExists)
        }
    }

    pub async fn find_pending_two_factor(&self, user_id: UserId) -> Result<Vec<u8>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT pending_two_factor_secret FROM users
             WHERE id = $1 AND pending_two_factor_secret IS NOT NULL",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn enable_two_factor(
        &self,
        user_id: UserId,
        sealed_secret: &[u8],
        step: i64,
        token_hash: &str,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let enabled = sqlx::query(
            "UPDATE users
             SET sealed_two_factor_secret = $2, pending_two_factor_secret = NULL,
                 last_two_factor_step = $3
             WHERE id = $1 AND pending_two_factor_secret = $2",
        )
        .bind(user_id)
        .bind(sealed_secret)
        .bind(step)
        .execute(&mut *transaction)
        .await?;
        if enabled.rows_affected() != 1 {
            return Err(DatabaseError::NotFound);
        }
        sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
            .bind(user_id)
            .bind(token_hash)
            .execute(&mut *transaction)
            .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "two_factor.enable",
                resource: "account",
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn use_two_factor_step(
        &self,
        user_id: UserId,
        step: i64,
    ) -> Result<bool, DatabaseError> {
        let used = sqlx::query(
            "UPDATE users SET last_two_factor_step = $2
             WHERE id = $1 AND last_two_factor_step < $2",
        )
        .bind(user_id)
        .bind(step)
        .execute(&self.pool)
        .await?;
        Ok(used.rows_affected() == 1)
    }

    pub async fn disable_two_factor(
        &self,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("UPDATE users SET sealed_two_factor_secret = NULL WHERE id = $1")
            .bind(user_id)
            .execute(&mut *transaction)
            .await?;
        let is_panel_public: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM server_domain WHERE is_panel_public)")
                .fetch_one(&mut *transaction)
                .await?;
        if is_panel_public {
            return Err(DatabaseError::PanelPublic);
        }
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "two_factor.disable",
                resource: "owner",
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn reset_two_factor(&self) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let owner: Option<UserId> = sqlx::query_scalar(
            "UPDATE users SET sealed_two_factor_secret = NULL, pending_two_factor_secret = NULL
             WHERE role = 'owner' RETURNING id",
        )
        .fetch_optional(&mut *transaction)
        .await?;
        sqlx::query("UPDATE server_domain SET is_panel_public = FALSE")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(owner)
            .execute(&mut *transaction)
            .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: None,
                action: "two_factor.reset",
                resource: "owner",
                ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }
}

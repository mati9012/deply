use std::net::IpAddr;

use deply_core::UserId;

use crate::{
    AuditEntry, AuditResult, Database, DatabaseError, GitHubConnection, audit::insert_audit,
};

impl Database {
    pub async fn find_github_connection(
        &self,
        user_id: UserId,
    ) -> Result<Option<GitHubConnection>, DatabaseError> {
        Ok(
            sqlx::query_as("SELECT * FROM github_connections WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn save_github_connection(
        &self,
        connection: &GitHubConnection,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO github_connections (app_id, slug, owner, sealed_private_key, user_id)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(connection.app_id)
        .bind(&connection.slug)
        .bind(&connection.owner)
        .bind(&connection.sealed_private_key)
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "github.connect",
                resource: &connection.slug,
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn remove_github_connection(
        &self,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let slug: String =
            sqlx::query_scalar("DELETE FROM github_connections WHERE user_id = $1 RETURNING slug")
                .bind(user_id)
                .fetch_one(&mut *transaction)
                .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "github.disconnect",
                resource: &slug,
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}

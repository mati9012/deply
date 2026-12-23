use std::net::{IpAddr, Ipv4Addr};

use deply_core::{ApplicationId, CommitSha, UserId};

use crate::{
    ApplicationRecord, AuditEntry, AuditResult, Database, DatabaseError, DeploymentRecord,
    NewDeployment, RequestedDeployment, audit::insert_audit,
};

impl Database {
    pub async fn set_deploy_on_push(
        &self,
        id: ApplicationId,
        is_enabled: bool,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let _: ApplicationId = sqlx::query_scalar(
            "UPDATE applications SET deploys_on_push = $2, watched_commit = NULL
             WHERE id = $1 RETURNING id",
        )
        .bind(id)
        .bind(is_enabled)
        .fetch_one(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: if is_enabled {
                    "application.watch"
                } else {
                    "application.unwatch"
                },
                resource: &id.to_string(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn list_watched_applications(&self) -> Result<Vec<ApplicationRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT * FROM application_details
             WHERE deploys_on_push AND NOT is_stopped
               AND NOT EXISTS (
                   SELECT FROM deployments
                   WHERE application_id = application_details.id AND finished_at IS NULL
               )
             ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn deploy_pushed_commit(
        &self,
        id: ApplicationId,
        commit: &CommitSha,
    ) -> Result<Option<DeploymentRecord>, DatabaseError> {
        let is_new: bool = sqlx::query_scalar(
            "SELECT deploys_on_push AND CASE
                 WHEN watched_commit IS NULL THEN NOT EXISTS (
                     SELECT FROM deployments WHERE application_id = $1 AND commit_sha = $2
                 )
                 ELSE watched_commit <> $2 AND $2 IS DISTINCT FROM (
                     SELECT commit_sha FROM deployments
                     WHERE application_id = $1 ORDER BY number DESC LIMIT 1
                 )
             END
             FROM applications WHERE id = $1",
        )
        .bind(id)
        .bind(commit)
        .fetch_one(&self.pool)
        .await?;
        let mut created = None;
        if is_new {
            let requested = self
                .request_deployment(NewDeployment {
                    application_id: id,
                    idempotency_key: None,
                    restores: None,
                    user_id: None,
                    ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
                })
                .await?;
            if let RequestedDeployment::Created(deployment) = requested {
                created = Some(deployment);
            }
        }
        sqlx::query(
            "UPDATE applications SET watched_commit = $2
             WHERE id = $1 AND deploys_on_push AND watched_commit IS DISTINCT FROM $2",
        )
        .bind(id)
        .bind(commit)
        .execute(&self.pool)
        .await?;
        Ok(created)
    }
}

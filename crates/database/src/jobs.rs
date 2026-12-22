use std::time::Duration;

use deply_core::{ApplicationId, DeploymentId, DeploymentStatus};
use sqlx::FromRow;
use time::OffsetDateTime;

use crate::{Database, DatabaseError};

#[derive(Debug, FromRow)]
pub struct ClaimedJob {
    pub deployment_id: DeploymentId,
    pub application_id: ApplicationId,
    pub attempts: i32,
}

impl Database {
    pub async fn claim_job(&self) -> Result<Option<ClaimedJob>, DatabaseError> {
        Ok(sqlx::query_as(
            "UPDATE jobs SET state = 'running', attempts = attempts + 1, started_at = now()
             FROM deployments
             WHERE deployments.id = jobs.deployment_id
               AND jobs.id = (
                   SELECT id FROM jobs WHERE state = 'queued' AND run_at <= now()
                   ORDER BY run_at LIMIT 1 FOR UPDATE SKIP LOCKED
               )
             RETURNING jobs.deployment_id, deployments.application_id, jobs.attempts",
        )
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn requeue_deployment(
        &self,
        id: DeploymentId,
        delay: Duration,
        reason: &str,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("UPDATE deployments SET status = $2 WHERE id = $1 AND finished_at IS NULL")
            .bind(id)
            .bind(DeploymentStatus::Queued)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "UPDATE jobs SET state = 'queued', run_at = $2, error = $3
             WHERE deployment_id = $1 AND state = 'running'",
        )
        .bind(id)
        .bind(OffsetDateTime::now_utc() + delay)
        .bind(reason)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn requeue_interrupted_jobs(&self) -> Result<u64, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "UPDATE deployments SET status = $1
             WHERE id IN (SELECT deployment_id FROM jobs WHERE state = 'running')
               AND finished_at IS NULL",
        )
        .bind(DeploymentStatus::Queued)
        .execute(&mut *transaction)
        .await?;
        let requeued = sqlx::query(
            "UPDATE jobs SET state = 'queued', run_at = now(), error = 'server restarted'
             WHERE state = 'running'",
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(requeued.rows_affected())
    }
}

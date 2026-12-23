use std::net::IpAddr;

use deply_core::{
    ApplicationId, CommitSha, DeploymentId, DeploymentStatus, Failure, JobId, UserId, Version,
};

use sqlx::PgConnection;

use crate::{
    AuditEntry, AuditResult, Database, DatabaseError, DeploymentLogRecord, DeploymentRecord,
    DeploymentStageRecord, DeploymentSummary, audit::insert_audit,
};

const DEPLOYMENT_PAGE_SIZE: i64 = 100;
const LOG_PAGE_SIZE: i64 = 1000;

pub struct NewDeployment<'a> {
    pub application_id: ApplicationId,
    pub idempotency_key: Option<&'a str>,
    pub restores: Option<DeploymentId>,
    pub user_id: Option<UserId>,
    pub ip: IpAddr,
}

pub enum RequestedDeployment {
    Created(DeploymentRecord),
    Repeated(DeploymentRecord),
}

impl Database {
    pub async fn request_deployment(
        &self,
        request: NewDeployment<'_>,
    ) -> Result<RequestedDeployment, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("SELECT id FROM applications WHERE id = $1 FOR UPDATE")
            .bind(request.application_id)
            .fetch_one(&mut *transaction)
            .await?;
        let repeated: Option<DeploymentRecord> = sqlx::query_as(
            "SELECT * FROM deployments WHERE application_id = $1 AND idempotency_key = $2",
        )
        .bind(request.application_id)
        .bind(request.idempotency_key)
        .fetch_optional(&mut *transaction)
        .await?;
        if let Some(deployment) = repeated {
            return Ok(RequestedDeployment::Repeated(deployment));
        }
        let deployment: DeploymentRecord = sqlx::query_as(
            "INSERT INTO deployments
             (id, application_id, number, version, status, idempotency_key, replaces_version,
              is_restore, commit_sha, commit_message, image_id, compose, port, health_path)
             SELECT $1, $2, coalesce(max(number), 0) + 1,
                    coalesce((SELECT version FROM deployments WHERE id = $5),
                             max(version) + 1, 0),
                    $3, $4,
                    (SELECT live.version FROM applications
                     JOIN deployments AS live ON live.id = applications.live_deployment_id
                     WHERE applications.id = $2),
                    $5 IS NOT NULL,
                    (SELECT commit_sha FROM deployments WHERE id = $5),
                    (SELECT commit_message FROM deployments WHERE id = $5),
                    (SELECT image_id FROM deployments WHERE id = $5),
                    (SELECT compose FROM deployments WHERE id = $5),
                    (SELECT coalesce(restored.port, applications.port)
                     FROM applications LEFT JOIN deployments AS restored ON restored.id = $5
                     WHERE applications.id = $2),
                    (SELECT coalesce(restored.health_path, applications.health_path)
                     FROM applications LEFT JOIN deployments AS restored ON restored.id = $5
                     WHERE applications.id = $2)
             FROM deployments WHERE application_id = $2
             RETURNING *",
        )
        .bind(DeploymentId::generate())
        .bind(request.application_id)
        .bind(DeploymentStatus::Queued)
        .bind(request.idempotency_key)
        .bind(request.restores)
        .fetch_one(&mut *transaction)
        .await
        .map_err(|error| match DatabaseError::from(error) {
            DatabaseError::AlreadyExists => DatabaseError::DeploymentInProgress,
            other => other,
        })?;
        sqlx::query("INSERT INTO jobs (id, deployment_id, state) VALUES ($1, $2, 'queued')")
            .bind(JobId::generate())
            .bind(deployment.id)
            .execute(&mut *transaction)
            .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: request.user_id,
                action: if request.restores.is_some() {
                    "deployment.restore"
                } else if request.user_id.is_none() {
                    "deployment.push"
                } else {
                    "deployment.create"
                },
                resource: &deployment.id.to_string(),
                ip: request.ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(RequestedDeployment::Created(deployment))
    }

    pub async fn list_deployments(
        &self,
        application_id: ApplicationId,
    ) -> Result<Vec<DeploymentRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT * FROM deployments WHERE application_id = $1 ORDER BY number DESC LIMIT $2",
        )
        .bind(application_id)
        .bind(DEPLOYMENT_PAGE_SIZE)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn find_deployment(
        &self,
        id: DeploymentId,
    ) -> Result<DeploymentRecord, DatabaseError> {
        Ok(sqlx::query_as("SELECT * FROM deployments WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn advance_deployment(
        &self,
        id: DeploymentId,
        from: DeploymentStatus,
        to: DeploymentStatus,
    ) -> Result<(), DatabaseError> {
        if !from.can_become(to) {
            return Err(DatabaseError::StaleDeployment);
        }
        let mut transaction = self.pool.begin().await?;
        let updated = sqlx::query(
            "UPDATE deployments SET status = $3
             WHERE id = $1 AND status = $2 AND NOT is_cancel_requested",
        )
        .bind(id)
        .bind(from)
        .bind(to)
        .execute(&mut *transaction)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(DatabaseError::StaleDeployment);
        }
        sqlx::query(
            "INSERT INTO deployment_stages (deployment_id, status) VALUES ($1, $2)
             ON CONFLICT (deployment_id, status) DO UPDATE SET started_at = now()",
        )
        .bind(id)
        .bind(to)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn save_commit(
        &self,
        id: DeploymentId,
        commit: &CommitSha,
        message: Option<&str>,
    ) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE deployments SET commit_sha = $2, commit_message = $3 WHERE id = $1")
            .bind(id)
            .bind(commit)
            .bind(message)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn save_image(
        &self,
        id: DeploymentId,
        image_id: &str,
        compose: Option<&str>,
    ) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE deployments SET image_id = $2, compose = $3 WHERE id = $1")
            .bind(id)
            .bind(image_id)
            .bind(compose)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn promote_deployment(
        &self,
        application_id: ApplicationId,
        id: DeploymentId,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "UPDATE deployments SET status = $2
             WHERE status = $3
               AND id = (SELECT live_deployment_id FROM applications WHERE id = $1 FOR UPDATE)",
        )
        .bind(application_id)
        .bind(DeploymentStatus::Successful)
        .bind(DeploymentStatus::Live)
        .execute(&mut *transaction)
        .await?;
        let promoted = sqlx::query(
            "UPDATE deployments SET status = $2, finished_at = now() WHERE id = $1 AND status = $3",
        )
        .bind(id)
        .bind(DeploymentStatus::Live)
        .bind(DeploymentStatus::SwitchingTraffic)
        .execute(&mut *transaction)
        .await?;
        if promoted.rows_affected() != 1 {
            return Err(DatabaseError::StaleDeployment);
        }
        sqlx::query(
            "UPDATE applications SET live_deployment_id = $2, is_stopped = FALSE WHERE id = $1",
        )
        .bind(application_id)
        .bind(id)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "UPDATE jobs SET state = 'succeeded', finished_at = now() WHERE deployment_id = $1",
        )
        .bind(id)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn fail_deployment(
        &self,
        id: DeploymentId,
        failure: &Failure,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "UPDATE deployments
             SET failed_stage = status, status = $2, failure_code = $3, failure_message = $4, finished_at = now()
             WHERE id = $1 AND finished_at IS NULL",
        )
        .bind(id)
        .bind(DeploymentStatus::Failed)
        .bind(failure.code)
        .bind(&failure.message)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "UPDATE jobs SET state = 'failed', error = $2, finished_at = now()
             WHERE deployment_id = $1 AND state = 'running'",
        )
        .bind(id)
        .bind(&failure.message)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn request_restore(
        &self,
        id: DeploymentId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<DeploymentRecord, DatabaseError> {
        let restored = self.find_deployment(id).await?;
        if restored.status != DeploymentStatus::Successful || restored.image_id.is_none() {
            return Err(DatabaseError::StaleDeployment);
        }
        let requested = self
            .request_deployment(NewDeployment {
                application_id: restored.application_id,
                idempotency_key: None,
                restores: Some(id),
                user_id: Some(user_id),
                ip,
            })
            .await?;
        Ok(match requested {
            RequestedDeployment::Created(deployment)
            | RequestedDeployment::Repeated(deployment) => deployment,
        })
    }

    pub async fn request_cancellation(
        &self,
        id: DeploymentId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<DeploymentRecord, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let job_state: String =
            sqlx::query_scalar("SELECT state FROM jobs WHERE deployment_id = $1 FOR UPDATE")
                .bind(id)
                .fetch_one(&mut *transaction)
                .await?;
        let requested = sqlx::query(
            "UPDATE deployments SET is_cancel_requested = TRUE
             WHERE id = $1 AND finished_at IS NULL AND status <> $2",
        )
        .bind(id)
        .bind(DeploymentStatus::SwitchingTraffic)
        .execute(&mut *transaction)
        .await?;
        if requested.rows_affected() != 1 {
            return Err(DatabaseError::StaleDeployment);
        }
        if job_state == "queued" {
            finish_cancellation(&mut transaction, id).await?;
        }
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "deployment.cancel",
                resource: &id.to_string(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        self.find_deployment(id).await
    }

    pub async fn is_cancel_requested(&self, id: DeploymentId) -> Result<bool, DatabaseError> {
        Ok(
            sqlx::query_scalar("SELECT is_cancel_requested FROM deployments WHERE id = $1")
                .bind(id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn cancel_deployment(&self, id: DeploymentId) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        finish_cancellation(&mut transaction, id).await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn list_stages(
        &self,
        id: DeploymentId,
    ) -> Result<Vec<DeploymentStageRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT status, started_at FROM deployment_stages
             WHERE deployment_id = $1 ORDER BY started_at",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn list_recent_deployments(&self) -> Result<Vec<DeploymentSummary>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT deployments.*, applications.name AS application_name,
                    projects.name AS project_name
             FROM deployments
             JOIN applications ON applications.id = deployments.application_id
             JOIN projects ON projects.id = applications.project_id
             ORDER BY deployments.created_at DESC LIMIT 100",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn list_live_versions(&self) -> Result<Vec<(ApplicationId, Version)>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT applications.id, deployments.version FROM applications
             JOIN deployments ON deployments.id = applications.live_deployment_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn list_latest_deployments(&self) -> Result<Vec<DeploymentRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT DISTINCT ON (application_id) * FROM deployments
             ORDER BY application_id, number DESC",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn append_log(
        &self,
        id: DeploymentId,
        message: &str,
    ) -> Result<DeploymentLogRecord, DatabaseError> {
        Ok(sqlx::query_as(
            "INSERT INTO deployment_logs (deployment_id, message) VALUES ($1, $2)
             RETURNING id, message, created_at",
        )
        .bind(id)
        .bind(message)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn list_logs(
        &self,
        id: DeploymentId,
        after: i64,
    ) -> Result<Vec<DeploymentLogRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT id, message, created_at FROM deployment_logs
             WHERE deployment_id = $1 AND id > $2 ORDER BY id LIMIT $3",
        )
        .bind(id)
        .bind(after)
        .bind(LOG_PAGE_SIZE)
        .fetch_all(&self.pool)
        .await?)
    }
}

async fn finish_cancellation(
    connection: &mut PgConnection,
    id: DeploymentId,
) -> Result<(), DatabaseError> {
    sqlx::query(
        "UPDATE deployments SET failed_stage = status, status = $2, finished_at = now()
         WHERE id = $1 AND finished_at IS NULL",
    )
    .bind(id)
    .bind(DeploymentStatus::Cancelled)
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "UPDATE jobs SET state = 'cancelled', finished_at = now()
         WHERE deployment_id = $1 AND state IN ('queued', 'running')",
    )
    .bind(id)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

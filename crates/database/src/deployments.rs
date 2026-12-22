use std::net::IpAddr;

use deply_core::{
    ApplicationId, CommitSha, DeploymentId, DeploymentStatus, Failure, JobId, UserId,
};

use crate::{
    AuditEntry, AuditResult, Database, DatabaseError, DeploymentLogRecord, DeploymentRecord,
    audit::insert_audit,
};

const DEPLOYMENT_PAGE_SIZE: i64 = 100;
const LOG_PAGE_SIZE: i64 = 1000;

pub struct NewDeployment<'a> {
    pub application_id: ApplicationId,
    pub idempotency_key: Option<&'a str>,
    pub user_id: UserId,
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
            "INSERT INTO deployments (id, application_id, number, status, idempotency_key)
             SELECT $1, $2, coalesce(max(number), 0) + 1, $3, $4
             FROM deployments WHERE application_id = $2
             RETURNING *",
        )
        .bind(DeploymentId::generate())
        .bind(request.application_id)
        .bind(DeploymentStatus::Queued)
        .bind(request.idempotency_key)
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
                user_id: Some(request.user_id),
                action: "deployment.create",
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
        let updated =
            sqlx::query("UPDATE deployments SET status = $3 WHERE id = $1 AND status = $2")
                .bind(id)
                .bind(from)
                .bind(to)
                .execute(&self.pool)
                .await?;
        if updated.rows_affected() == 1 {
            Ok(())
        } else {
            Err(DatabaseError::StaleDeployment)
        }
    }

    pub async fn save_commit(
        &self,
        id: DeploymentId,
        commit: &CommitSha,
    ) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE deployments SET commit_sha = $2 WHERE id = $1")
            .bind(id)
            .bind(commit)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn save_image(&self, id: DeploymentId, image_id: &str) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE deployments SET image_id = $2 WHERE id = $1")
            .bind(id)
            .bind(image_id)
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
        sqlx::query("UPDATE applications SET live_deployment_id = $2 WHERE id = $1")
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
             SET status = $2, failure_code = $3, failure_message = $4, finished_at = now()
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

    pub async fn append_log(&self, id: DeploymentId, message: &str) -> Result<(), DatabaseError> {
        sqlx::query("INSERT INTO deployment_logs (deployment_id, message) VALUES ($1, $2)")
            .bind(id)
            .bind(message)
            .execute(&self.pool)
            .await?;
        Ok(())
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

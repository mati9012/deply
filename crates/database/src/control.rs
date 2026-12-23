use std::net::IpAddr;

use deply_core::{ApplicationId, ProjectId, UserId};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::{
    AuditEntry, AuditResult, Database, DatabaseError, application_backups::require_no_data_task,
    audit::insert_audit,
};

pub struct ApplicationLock {
    pub(crate) transaction: Transaction<'static, Postgres>,
    application_id: ApplicationId,
}

impl Database {
    pub async fn lock_application(
        &self,
        application_id: ApplicationId,
    ) -> Result<ApplicationLock, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("SELECT id FROM applications WHERE id = $1 FOR UPDATE")
            .bind(application_id)
            .fetch_one(&mut *transaction)
            .await?;
        let is_deploying: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM deployments JOIN jobs ON jobs.deployment_id = deployments.id
                 WHERE deployments.application_id = $1 AND jobs.state IN ('queued', 'running')
             )",
        )
        .bind(application_id)
        .fetch_one(&mut *transaction)
        .await?;
        if is_deploying {
            return Err(DatabaseError::DeploymentInProgress);
        }
        require_no_data_task(&mut transaction, application_id).await?;
        Ok(ApplicationLock {
            transaction,
            application_id,
        })
    }
}

impl ApplicationLock {
    pub async fn set_stopped(&mut self, is_stopped: bool) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE applications SET is_stopped = $2 WHERE id = $1")
            .bind(self.application_id)
            .bind(is_stopped)
            .execute(&mut *self.transaction)
            .await?;
        Ok(())
    }

    pub async fn delete(mut self, user_id: UserId, ip: IpAddr) -> Result<(), DatabaseError> {
        let id = self.application_id;
        for statement in [
            "UPDATE applications SET live_deployment_id = NULL WHERE id = $1",
            "DELETE FROM deployments WHERE application_id = $1",
            "DELETE FROM application_restores WHERE application_id = $1",
            "DELETE FROM application_backups WHERE application_id = $1",
        ] {
            sqlx::query(statement)
                .bind(id)
                .execute(&mut *self.transaction)
                .await?;
        }
        let project_id =
            sqlx::query_scalar("DELETE FROM applications WHERE id = $1 RETURNING project_id")
                .bind(id)
                .fetch_one(&mut *self.transaction)
                .await?;
        delete_empty_project(&mut self.transaction, project_id).await?;
        self.commit("application.delete", user_id, ip).await
    }

    pub async fn commit(
        mut self,
        action: &'static str,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        insert_audit(
            &mut *self.transaction,
            AuditEntry {
                user_id: Some(user_id),
                action,
                resource: &self.application_id.to_string(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        self.transaction.commit().await?;
        Ok(())
    }
}

pub async fn delete_empty_project(
    connection: &mut PgConnection,
    id: ProjectId,
) -> Result<(), DatabaseError> {
    sqlx::query("SELECT id FROM projects WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *connection)
        .await?;
    sqlx::query(
        "DELETE FROM projects WHERE id = $1
             AND NOT EXISTS (SELECT FROM applications WHERE project_id = $1)
             AND NOT EXISTS (SELECT FROM databases WHERE project_id = $1)",
    )
    .bind(id)
    .execute(connection)
    .await?;
    Ok(())
}

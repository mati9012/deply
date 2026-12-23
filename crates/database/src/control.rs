use std::net::IpAddr;

use deply_core::{ApplicationId, UserId};
use sqlx::{Postgres, Transaction};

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

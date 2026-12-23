use std::net::IpAddr;

use deply_core::{ApplicationId, ProjectId, Slug, UserId};
use sqlx::types::Json;

use crate::{
    ApplicationRecord, ApplicationSettings, AuditEntry, AuditResult, Database, DatabaseError,
    LiveApplication, NewApplication, ProjectRecord, audit::insert_audit,
    server_domain::assign_addresses,
};

impl Database {
    pub async fn create_project(
        &self,
        name: &Slug,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<ProjectRecord, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let project: ProjectRecord =
            sqlx::query_as("INSERT INTO projects (id, name) VALUES ($1, $2) RETURNING *")
                .bind(ProjectId::generate())
                .bind(name)
                .fetch_one(&mut *transaction)
                .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "project.create",
                resource: &project.id.to_string(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(project)
    }

    pub async fn list_projects(&self) -> Result<Vec<ProjectRecord>, DatabaseError> {
        Ok(sqlx::query_as("SELECT * FROM projects ORDER BY name")
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn create_application(
        &self,
        application: &NewApplication,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<ApplicationRecord, DatabaseError> {
        let id = ApplicationId::generate();
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO applications
             (id, project_id, name, repository, branch, port, health_path, memory_mb, cpu_millis,
              source, compose_file, main_service, addresses, is_public,
              github_user_id, is_owner_controlled)
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
                    $14 AND EXISTS (SELECT FROM server_domain),
                    $15, EXISTS (SELECT FROM users WHERE id = $15 AND role = 'owner')",
        )
        .bind(id)
        .bind(application.project_id)
        .bind(&application.name)
        .bind(&application.settings.repository)
        .bind(&application.settings.branch)
        .bind(i32::from(application.settings.port))
        .bind(&application.settings.health_path)
        .bind(application.settings.limits.memory_mb)
        .bind(application.settings.limits.cpu_millis)
        .bind(application.settings.source)
        .bind(&application.settings.compose_file)
        .bind(&application.settings.main_service)
        .bind(Json(&application.settings.addresses))
        .bind(application.is_public)
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
        assign_addresses(&mut transaction, id).await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "application.create",
                resource: &id.to_string(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        self.find_application(id).await
    }

    pub async fn update_application(
        &self,
        id: ApplicationId,
        settings: &ApplicationSettings,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<ApplicationRecord, DatabaseError> {
        let mut lock = self.lock_application(id).await?;
        sqlx::query(
            "UPDATE applications
             SET repository = $2, branch = $3, port = $4, health_path = $5,
                 memory_mb = $6, cpu_millis = $7,
                 source = $8, compose_file = $9, main_service = $10,
                 addresses = $11,
                 github_user_id = CASE
                     WHEN repository = $2 THEN coalesce(github_user_id, $12) ELSE $12
                 END,
                 is_owner_controlled = CASE
                     WHEN EXISTS (SELECT FROM users WHERE id = $12 AND role = 'owner')
                         THEN repository <> $2 OR coalesce(github_user_id, $12) = $12
                     ELSE is_owner_controlled AND repository = $2 AND branch = $3 AND source = $8
                         AND compose_file IS NOT DISTINCT FROM $9
                         AND main_service IS NOT DISTINCT FROM $10
                 END
             WHERE id = $1",
        )
        .bind(id)
        .bind(&settings.repository)
        .bind(&settings.branch)
        .bind(i32::from(settings.port))
        .bind(&settings.health_path)
        .bind(settings.limits.memory_mb)
        .bind(settings.limits.cpu_millis)
        .bind(settings.source)
        .bind(&settings.compose_file)
        .bind(&settings.main_service)
        .bind(Json(&settings.addresses))
        .bind(user_id)
        .execute(&mut *lock.transaction)
        .await?;
        assign_addresses(&mut lock.transaction, id).await?;
        lock.commit("application.update", user_id, ip).await?;
        self.find_application(id).await
    }

    pub async fn list_all_applications(&self) -> Result<Vec<ApplicationRecord>, DatabaseError> {
        Ok(
            sqlx::query_as("SELECT * FROM application_details ORDER BY project_name, name")
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn list_applications(
        &self,
        project_id: ProjectId,
    ) -> Result<Vec<ApplicationRecord>, DatabaseError> {
        Ok(
            sqlx::query_as("SELECT * FROM application_details WHERE project_id = $1 ORDER BY name")
                .bind(project_id)
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn find_application(
        &self,
        id: ApplicationId,
    ) -> Result<ApplicationRecord, DatabaseError> {
        Ok(
            sqlx::query_as("SELECT * FROM application_details WHERE id = $1")
                .bind(id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn list_live_applications(&self) -> Result<Vec<LiveApplication>, DatabaseError> {
        self.live_applications(None).await
    }

    pub async fn find_live_application(
        &self,
        id: ApplicationId,
    ) -> Result<LiveApplication, DatabaseError> {
        self.live_applications(Some(id))
            .await?
            .pop()
            .ok_or(DatabaseError::NotDeployed)
    }

    async fn live_applications(
        &self,
        only: Option<ApplicationId>,
    ) -> Result<Vec<LiveApplication>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT applications.*, deployments.id AS deployment_id, deployments.image_id,
                    deployments.port AS live_port, deployments.compose
             FROM application_details AS applications
             JOIN deployments ON deployments.id = applications.live_deployment_id
             WHERE deployments.image_id IS NOT NULL AND ($1 IS NULL OR applications.id = $1)
             ORDER BY applications.id",
        )
        .bind(only)
        .fetch_all(&self.pool)
        .await?)
    }
}

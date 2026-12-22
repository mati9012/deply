use std::net::IpAddr;

use deply_core::{ApplicationId, ProjectId, Slug, UserId};

use crate::{
    ApplicationRecord, ApplicationSettings, AuditEntry, AuditResult, Database, DatabaseError,
    LiveApplication, NewApplication, ProjectRecord, audit::insert_audit,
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
             (id, project_id, name, repository, branch, port, health_path, memory_mb, cpu_millis)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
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
        .execute(&mut *transaction)
        .await?;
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
                 memory_mb = $6, cpu_millis = $7
             WHERE id = $1",
        )
        .bind(id)
        .bind(&settings.repository)
        .bind(&settings.branch)
        .bind(i32::from(settings.port))
        .bind(&settings.health_path)
        .bind(settings.limits.memory_mb)
        .bind(settings.limits.cpu_millis)
        .execute(&mut *lock.transaction)
        .await?;
        lock.commit("application.update", user_id, ip).await?;
        self.find_application(id).await
    }

    pub async fn list_all_applications(&self) -> Result<Vec<ApplicationRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT applications.*, projects.name AS project_name
             FROM applications JOIN projects ON projects.id = applications.project_id
             ORDER BY projects.name, applications.name",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn list_applications(
        &self,
        project_id: ProjectId,
    ) -> Result<Vec<ApplicationRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT applications.*, projects.name AS project_name
             FROM applications JOIN projects ON projects.id = applications.project_id
             WHERE applications.project_id = $1 ORDER BY applications.name",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn find_application(
        &self,
        id: ApplicationId,
    ) -> Result<ApplicationRecord, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT applications.*, projects.name AS project_name
             FROM applications JOIN projects ON projects.id = applications.project_id
             WHERE applications.id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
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
            "SELECT applications.*, projects.name AS project_name,
                    deployments.id AS deployment_id, deployments.image_id,
                    deployments.port AS live_port
             FROM applications
             JOIN projects ON projects.id = applications.project_id
             JOIN deployments ON deployments.id = applications.live_deployment_id
             WHERE deployments.image_id IS NOT NULL AND ($1 IS NULL OR applications.id = $1)
             ORDER BY applications.id",
        )
        .bind(only)
        .fetch_all(&self.pool)
        .await?)
    }
}

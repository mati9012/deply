use std::net::IpAddr;

use deply_core::{ApplicationId, ProjectId, Slug, UserId};

use crate::{
    ApplicationRecord, AuditEntry, AuditResult, Database, DatabaseError, LiveApplication,
    NewApplication, ProjectRecord, audit::insert_audit,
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
        .bind(&application.repository)
        .bind(&application.branch)
        .bind(i32::from(application.port))
        .bind(&application.health_path)
        .bind(application.limits.memory_mb)
        .bind(application.limits.cpu_millis)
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
        Ok(sqlx::query_as(
            "SELECT applications.*, projects.name AS project_name,
                    deployments.id AS deployment_id, deployments.image_id
             FROM applications
             JOIN projects ON projects.id = applications.project_id
             JOIN deployments ON deployments.id = applications.live_deployment_id
             WHERE deployments.image_id IS NOT NULL
             ORDER BY applications.id",
        )
        .fetch_all(&self.pool)
        .await?)
    }
}

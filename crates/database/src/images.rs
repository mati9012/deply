use deply_core::DeploymentStatus;

use crate::{Database, DatabaseError};

const KEPT_VERSIONS: i64 = 3;

impl Database {
    pub async fn forget_old_images(&self) -> Result<(), DatabaseError> {
        sqlx::query(
            "WITH live AS (
                 SELECT deployments.application_id, deployments.version
                 FROM applications
                 JOIN deployments ON deployments.id = applications.live_deployment_id
             ), kept AS (
                 SELECT application_id, version FROM live
                 UNION ALL
                 SELECT application_id, version FROM (
                     SELECT application_id, version, row_number() OVER (
                         PARTITION BY application_id ORDER BY max(number) DESC
                     ) AS position
                     FROM deployments
                     WHERE status = $1 AND (application_id, version) NOT IN (SELECT * FROM live)
                     GROUP BY application_id, version
                 ) AS ranked
                 WHERE position <= $2
             )
             UPDATE deployments SET image_id = NULL
             WHERE image_id IS NOT NULL AND finished_at IS NOT NULL AND status <> $3
                 AND (status <> $1 OR (application_id, version) NOT IN (SELECT * FROM kept))",
        )
        .bind(DeploymentStatus::Successful)
        .bind(KEPT_VERSIONS)
        .bind(DeploymentStatus::Live)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_used_images(&self) -> Result<Vec<String>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT image_id FROM deployments WHERE image_id IS NOT NULL
             UNION
             SELECT images.value
             FROM deployments, jsonb_each_text(compose::jsonb -> 'images') AS images
             WHERE image_id IS NOT NULL AND compose IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn list_replaced_images(&self) -> Result<Vec<String>, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT images.value
             FROM deployments, jsonb_each_text(compose::jsonb -> 'images') AS images
             WHERE image_id IS NULL AND compose IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await?)
    }
}

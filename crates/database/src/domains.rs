use std::net::IpAddr;

use deply_core::{ApplicationId, DomainId, DomainName, ServiceName, UserId};
use time::OffsetDateTime;

use crate::{AuditEntry, AuditResult, Database, DatabaseError, DomainRecord, audit::insert_audit};

impl Database {
    pub async fn list_domains(&self) -> Result<Vec<DomainRecord>, DatabaseError> {
        self.domains(None).await
    }

    pub async fn find_domain(&self, id: DomainId) -> Result<DomainRecord, DatabaseError> {
        self.domains(Some(id))
            .await?
            .pop()
            .ok_or(DatabaseError::NotFound)
    }

    async fn domains(&self, only: Option<DomainId>) -> Result<Vec<DomainRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT domains.*, applications.name AS application_name,
                    projects.name AS project_name
             FROM domains
             JOIN applications ON applications.id = domains.application_id
             JOIN projects ON projects.id = applications.project_id
             WHERE $1 IS NULL OR domains.id = $1
             ORDER BY domains.created_at",
        )
        .bind(only)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn add_domain(
        &self,
        application_id: ApplicationId,
        hostname: &DomainName,
        service: Option<&ServiceName>,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<DomainRecord, DatabaseError> {
        let id = DomainId::generate();
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO domains (id, application_id, hostname, service) VALUES ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(application_id)
        .bind(hostname)
        .bind(service)
        .execute(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "domain.add",
                resource: hostname.as_str(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        self.find_domain(id).await
    }

    pub async fn remove_domain(
        &self,
        id: DomainId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<ApplicationId, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let (application_id, hostname): (ApplicationId, DomainName) = sqlx::query_as(
            "DELETE FROM domains WHERE id = $1 AND NOT is_managed
                 RETURNING application_id, hostname",
        )
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "domain.remove",
                resource: hostname.as_str(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(application_id)
    }

    pub async fn save_domain_addresses(
        &self,
        id: DomainId,
        addresses: &[String],
        is_verified: bool,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE domains
             SET checked_at = now(), found_addresses = $2,
                 verified_at = CASE WHEN $3 THEN now() END
             WHERE id = $1",
        )
        .bind(id)
        .bind(addresses)
        .bind(is_verified)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn save_certificate_expiry(
        &self,
        id: DomainId,
        expires_at: OffsetDateTime,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE domains SET checked_at = now(), certificate_expires_at = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

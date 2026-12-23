use std::net::IpAddr;

use deply_core::{ApplicationId, DomainId, DomainName, ServerDomain, ServiceName, UserId};
use sqlx::PgConnection;

use crate::{
    ApplicationRecord, AuditEntry, AuditResult, Database, DatabaseError, ServerDomainRecord,
    audit::insert_audit,
};

impl Database {
    pub async fn find_server_domain(&self) -> Result<Option<ServerDomainRecord>, DatabaseError> {
        Ok(sqlx::query_as("SELECT * FROM server_domain")
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn set_server_domain(
        &self,
        domain: &ServerDomain,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO server_domain (hostname) VALUES ($1)
             ON CONFLICT (is_only) DO UPDATE
             SET hostname = $1, found_addresses = '{}', verified_at = NULL
             WHERE server_domain.hostname <> $1",
        )
        .bind(domain)
        .execute(&mut *transaction)
        .await?;
        let applications: Vec<ApplicationId> =
            sqlx::query_scalar("SELECT id FROM applications WHERE is_public ORDER BY created_at")
                .fetch_all(&mut *transaction)
                .await?;
        for id in applications {
            assign_addresses(&mut transaction, id).await?;
        }
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "server_domain.set",
                resource: domain.hostname().as_str(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn remove_server_domain(
        &self,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let hostname: DomainName =
            sqlx::query_scalar("DELETE FROM server_domain RETURNING hostname")
                .fetch_one(&mut *transaction)
                .await?;
        sqlx::query("DELETE FROM domains WHERE is_managed")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("UPDATE applications SET is_public = FALSE")
            .execute(&mut *transaction)
            .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "server_domain.remove",
                resource: hostname.as_str(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn save_server_domain_addresses(
        &self,
        domain: &ServerDomain,
        addresses: &[String],
        is_verified: bool,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE server_domain
             SET found_addresses = $2,
                 verified_at = CASE WHEN $3 THEN coalesce(verified_at, now()) END
             WHERE hostname = $1",
        )
        .bind(domain)
        .bind(addresses)
        .bind(is_verified)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_panel_visibility(
        &self,
        is_public: bool,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let has_two_factor: bool = sqlx::query_scalar(
            "SELECT sealed_two_factor_secret IS NOT NULL FROM users WHERE id = $1 FOR UPDATE",
        )
        .bind(user_id)
        .fetch_one(&mut *transaction)
        .await?;
        if is_public && !has_two_factor {
            return Err(DatabaseError::TwoFactorMissing);
        }
        let server: ServerDomain =
            sqlx::query_scalar("UPDATE server_domain SET is_panel_public = $1 RETURNING hostname")
                .bind(is_public)
                .fetch_one(&mut *transaction)
                .await?;
        let is_taken: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM domains WHERE hostname = $1)")
                .bind(server.panel_hostname())
                .fetch_one(&mut *transaction)
                .await?;
        if is_public && is_taken {
            return Err(DatabaseError::AlreadyExists);
        }
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: if is_public {
                    "panel.publish"
                } else {
                    "panel.unpublish"
                },
                resource: server.hostname().as_str(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn set_visibility(
        &self,
        id: ApplicationId,
        is_public: bool,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let _: ApplicationId =
            sqlx::query_scalar("UPDATE applications SET is_public = $2 WHERE id = $1 RETURNING id")
                .bind(id)
                .bind(is_public)
                .fetch_one(&mut *transaction)
                .await?;
        assign_addresses(&mut transaction, id).await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: if is_public {
                    "application.publish"
                } else {
                    "application.unpublish"
                },
                resource: &id.to_string(),
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn list_public_addresses(
        &self,
        id: ApplicationId,
    ) -> Result<Vec<(Option<ServiceName>, DomainName)>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT DISTINCT ON (service) service, hostname FROM domains
             WHERE application_id = $1 AND (is_managed OR certificate_expires_at > now())
             ORDER BY service, is_managed, created_at",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?)
    }
}

pub(crate) async fn assign_addresses(
    connection: &mut PgConnection,
    id: ApplicationId,
) -> Result<(), DatabaseError> {
    let server: Option<ServerDomain> = sqlx::query_scalar("SELECT hostname FROM server_domain")
        .fetch_optional(&mut *connection)
        .await?;
    let application: ApplicationRecord =
        sqlx::query_as("SELECT * FROM application_details WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *connection)
            .await?;
    let server = server.filter(|_| application.is_public);
    let mut missing: Vec<Option<&ServiceName>> = if server.is_some() {
        let services = application.addresses.iter().map(|address| &address.service);
        [None].into_iter().chain(services.map(Some)).collect()
    } else {
        Vec::new()
    };
    let assigned: Vec<(DomainId, Option<ServiceName>, DomainName)> = sqlx::query_as(
        "SELECT id, service, hostname FROM domains WHERE application_id = $1 AND is_managed",
    )
    .bind(id)
    .fetch_all(&mut *connection)
    .await?;
    for (domain_id, service, hostname) in assigned {
        let position = missing
            .iter()
            .position(|wanted| *wanted == service.as_ref())
            .filter(|_| {
                server
                    .as_ref()
                    .is_some_and(|server| server.contains(&hostname))
            });
        if let Some(position) = position {
            missing.swap_remove(position);
        } else {
            sqlx::query("DELETE FROM domains WHERE id = $1")
                .bind(domain_id)
                .execute(&mut *connection)
                .await?;
        }
    }
    let Some(server) = server else {
        return Ok(());
    };
    for service in missing {
        for hostname in server.candidates(service, &application.name, &application.project_name) {
            let inserted = sqlx::query(
                "INSERT INTO domains (id, application_id, hostname, service, is_managed)
                 VALUES ($1, $2, $3, $4, TRUE) ON CONFLICT (hostname) DO NOTHING",
            )
            .bind(DomainId::generate())
            .bind(id)
            .bind(&hostname)
            .bind(service)
            .execute(&mut *connection)
            .await?;
            if inserted.rows_affected() == 1 {
                break;
            }
        }
    }
    Ok(())
}

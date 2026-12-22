use std::net::IpAddr;

use deply_core::UserId;
use sqlx::{Executor, Postgres};

use crate::{Database, DatabaseError};

#[derive(Clone, Copy)]
pub enum AuditResult {
    Success,
    Failure,
}

impl AuditResult {
    fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
        }
    }
}

pub struct AuditEntry<'a> {
    pub user_id: Option<UserId>,
    pub action: &'static str,
    pub resource: &'a str,
    pub ip: IpAddr,
    pub result: AuditResult,
}

impl Database {
    pub async fn record_audit(&self, entry: AuditEntry<'_>) -> Result<(), DatabaseError> {
        insert_audit(&self.pool, entry).await
    }
}

pub(crate) async fn insert_audit(
    executor: impl Executor<'_, Database = Postgres>,
    entry: AuditEntry<'_>,
) -> Result<(), DatabaseError> {
    sqlx::query(
        "INSERT INTO audit_logs (user_id, action, resource, ip, result) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(entry.user_id)
    .bind(entry.action)
    .bind(entry.resource)
    .bind(entry.ip.to_string())
    .bind(entry.result.as_str())
    .execute(executor)
    .await?;
    Ok(())
}

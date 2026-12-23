use std::{
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

use deply_core::{EmailAddress, UserId};
use sqlx::{Executor, Postgres};
use time::OffsetDateTime;

use crate::{
    AuditEntry, AuditResult, Database, DatabaseError, LoginRecord, SessionRecord,
    audit::insert_audit,
};

const SESSION_LIFETIME: Duration = Duration::from_hours(7 * 24);
const SESSION_IDLE_LIMIT: Duration = Duration::from_hours(24);
const SETUP_CODE_LIFETIME: Duration = Duration::from_mins(10);
const SETUP_CODE_ATTEMPTS: i32 = 5;

pub struct NewSession<'a> {
    pub token_hash: &'a str,
    pub replaced_token_hash: Option<&'a str>,
    pub ip: IpAddr,
}

impl Database {
    pub async fn replace_setup_code(&self, code_hash: &str) -> Result<bool, DatabaseError> {
        let stored = sqlx::query(
            "INSERT INTO setup_codes (code_hash, remaining_attempts, expires_at)
             SELECT $1, $2, $3 WHERE NOT EXISTS (SELECT 1 FROM users)
             ON CONFLICT (singleton) DO UPDATE
             SET code_hash = excluded.code_hash,
                 remaining_attempts = excluded.remaining_attempts,
                 expires_at = excluded.expires_at",
        )
        .bind(code_hash)
        .bind(SETUP_CODE_ATTEMPTS)
        .bind(OffsetDateTime::now_utc() + SETUP_CODE_LIFETIME)
        .execute(&self.pool)
        .await?;
        Ok(stored.rows_affected() == 1)
    }

    pub async fn register_owner(
        &self,
        email: &EmailAddress,
        password_hash: &str,
        code_hash: &str,
        session: NewSession<'_>,
    ) -> Result<SessionRecord, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let expected_hash: Option<String> = sqlx::query_scalar(
            "SELECT code_hash FROM setup_codes
             WHERE expires_at > now() AND remaining_attempts > 0 FOR UPDATE",
        )
        .fetch_optional(&mut *transaction)
        .await?;
        if expected_hash.as_deref() != Some(code_hash) {
            sqlx::query(
                "UPDATE setup_codes SET remaining_attempts = remaining_attempts - 1
                 WHERE remaining_attempts > 0",
            )
            .execute(&mut *transaction)
            .await?;
            transaction.commit().await?;
            return Err(DatabaseError::InvalidSetupCode);
        }
        sqlx::query("DELETE FROM setup_codes")
            .execute(&mut *transaction)
            .await?;
        let user_id = UserId::generate();
        sqlx::query(
            "INSERT INTO users (id, email, password_hash, role) VALUES ($1, $2, $3, 'owner')",
        )
        .bind(user_id)
        .bind(email)
        .bind(password_hash)
        .execute(&mut *transaction)
        .await?;
        insert_session(&mut *transaction, user_id, &session).await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "auth.register",
                resource: "owner",
                ip: session.ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(SessionRecord {
            user_id,
            email: email.to_string(),
            has_two_factor: false,
            is_owner: true,
        })
    }

    pub async fn is_session_active(&self, token_hash: &str) -> Result<bool, DatabaseError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM sessions
                 WHERE token_hash = $1 AND expires_at > now() AND last_seen_at > $2
             )",
        )
        .bind(token_hash)
        .bind(OffsetDateTime::now_utc() - SESSION_IDLE_LIMIT)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn find_login(&self, email: &str) -> Result<Option<LoginRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "SELECT id AS user_id, email, password_hash, sealed_two_factor_secret,
                    role = 'owner' AS is_owner
             FROM users WHERE email = $1",
        )
        .bind(email)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn start_session(
        &self,
        user_id: UserId,
        session: NewSession<'_>,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1 OR expires_at <= now()")
            .bind(session.replaced_token_hash)
            .execute(&mut *transaction)
            .await?;
        insert_session(&mut *transaction, user_id, &session).await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "auth.login",
                resource: "session",
                ip: session.ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn find_session(
        &self,
        token_hash: &str,
    ) -> Result<Option<SessionRecord>, DatabaseError> {
        Ok(sqlx::query_as(
            "UPDATE sessions SET last_seen_at = now() FROM users
             WHERE sessions.token_hash = $1
               AND sessions.user_id = users.id
               AND sessions.expires_at > now()
               AND sessions.last_seen_at > $2
             RETURNING users.id AS user_id, users.email,
                       users.sealed_two_factor_secret IS NOT NULL AS has_two_factor,
                       users.role = 'owner' AS is_owner",
        )
        .bind(token_hash)
        .bind(OffsetDateTime::now_utc() - SESSION_IDLE_LIMIT)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn change_password(
        &self,
        user_id: UserId,
        password_hash: &str,
        token_hash: &str,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
            .bind(user_id)
            .bind(password_hash)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
            .bind(user_id)
            .bind(token_hash)
            .execute(&mut *transaction)
            .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "auth.password",
                resource: "account",
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        Ok(transaction.commit().await?)
    }

    pub async fn reset_password(&self, password_hash: &str) -> Result<String, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let (user_id, email): (UserId, String) = sqlx::query_as(
            "UPDATE users SET password_hash = $1 WHERE role = 'owner' RETURNING id, email",
        )
        .bind(password_hash)
        .fetch_one(&mut *transaction)
        .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *transaction)
            .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: None,
                action: "auth.password_reset",
                resource: "owner",
                ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(email)
    }

    pub async fn end_session(
        &self,
        token_hash: &str,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(token_hash)
            .execute(&mut *transaction)
            .await?;
        insert_audit(
            &mut *transaction,
            AuditEntry {
                user_id: Some(user_id),
                action: "auth.logout",
                resource: "session",
                ip,
                result: AuditResult::Success,
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}

async fn insert_session(
    executor: impl Executor<'_, Database = Postgres>,
    user_id: UserId,
    session: &NewSession<'_>,
) -> Result<(), DatabaseError> {
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1, $2, $3)")
        .bind(session.token_hash)
        .bind(user_id)
        .bind(OffsetDateTime::now_utc() + SESSION_LIFETIME)
        .execute(executor)
        .await?;
    Ok(())
}

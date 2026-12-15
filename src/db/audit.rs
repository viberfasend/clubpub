//! Append-only audit log (§5.11.5): moderation actions, admin logins and
//! CLI commands. `account_id` is `ON DELETE SET NULL`, so the entry survives
//! deletion of the account; CLI entries have `account_id = NULL` and
//! `detail = 'cli'`, API entries `detail = 'api'` (§5.11.5).
//! Retention: 1 year (§5.13.2).
//!
//! Spec: §5.3 `audit_log`, §5.11.5, §5.13.2

use sqlx::SqlitePool;

/// Appends one audit entry; returns its id.
///
/// Spec: §5.11.5
pub async fn log(
    pool: &SqlitePool,
    account_id: Option<i64>,
    action: &str,
    target: Option<&str>,
    detail: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO audit_log (account_id, action, target, detail) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(account_id)
    .bind(action)
    .bind(target)
    .bind(detail)
    .fetch_one(pool)
    .await
}

/// One `audit_log` row with the account email resolved (§5.10.5
/// `AuditEntry`; NULL when the account was deleted, §5.3).
///
/// Spec: §5.10.5, §5.3
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AuditRow {
    pub id: i64,
    pub at: String,
    pub account_id: Option<i64>,
    pub account_email: Option<String>,
    pub action: String,
    pub target: Option<String>,
    pub detail: String,
}

/// Lists the entries newest first (§5.10.3: the admin audit log is
/// read-only, newest first, paged).
///
/// Spec: §5.10.3, §5.10.5
pub async fn list_page(
    pool: &SqlitePool,
    limit: i64,
    offset: i64,
) -> Result<Vec<AuditRow>, sqlx::Error> {
    sqlx::query_as::<_, AuditRow>(
        "SELECT a.id, a.at, a.account_id, account.email AS account_email,
                a.action, a.target, a.detail
         FROM audit_log a LEFT JOIN account ON account.id = a.account_id
         ORDER BY a.id DESC LIMIT ? OFFSET ?",
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Number of audit entries (for the paging response, §5.10.1).
///
/// Spec: §5.10.1
pub async fn count(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM audit_log")
        .fetch_one(pool)
        .await
}

/// Deletes entries older than `before` (retention job: 1 year, §5.13.2).
///
/// Spec: §5.13.2
pub async fn purge_older_than(pool: &SqlitePool, before: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM audit_log WHERE at < ?")
        .bind(before)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

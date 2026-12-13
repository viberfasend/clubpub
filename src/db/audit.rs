//! Append-only audit log (§5.11.5): moderation actions and CLI commands.
//! `account_id` is `ON DELETE SET NULL`, so the entry survives deletion of
//! the account; CLI entries have `account_id = NULL` and `detail = 'cli'`.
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

/// Lists the newest entries first (admin view comes with the admin API).
///
/// Spec: §5.10.3 admin views
#[allow(dead_code)]
pub async fn list_recent(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<(i64, String, Option<i64>, String, Option<String>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, at, account_id, action, target, detail FROM audit_log ORDER BY id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

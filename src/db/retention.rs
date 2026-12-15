//! Daily retention job (§5.13.2): sessions until expiry, received
//! activities and inbox queue 7 days, delivery jobs `done` 24 h / `failed`
//! 7 days, tombstones 90 days, remote actors 30 days after `last_used_at`,
//! idle `host_health` rows 30 days, audit log 1 year. Runs daily in the server process.
//!
//! Spec: §5.13.2, §5.7.1

use sqlx::SqlitePool;
use std::time::Duration;

/// Interval between two retention runs: 24 h.
///
/// Spec: §5.13.2 (daily)
pub const RETENTION_INTERVAL: Duration = Duration::from_secs(24 * 3600);

/// RFC 3339 UTC now.
fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// RFC 3339 UTC `days` ago.
fn days_ago(days: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::days(days))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// One retention pass over all tables of §5.13.2. Returns the deleted row
/// counts per group.
///
/// Spec: §5.13.2
pub async fn cleanup(pool: &SqlitePool) -> anyhow::Result<()> {
    let now = now_str();
    crate::db::accounts::purge_expired_sessions(pool, &now).await?;
    crate::db::queue::cleanup_inbox(pool, &days_ago(7)).await?;
    crate::db::queue::cleanup_jobs(pool, &days_ago(1), &days_ago(7)).await?;
    // Tombstones 90 days (§5.13.2).
    sqlx::query("DELETE FROM event WHERE deleted IS NOT NULL AND deleted < ?")
        .bind(days_ago(90))
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM note WHERE deleted IS NOT NULL AND deleted < ?")
        .bind(days_ago(90))
        .execute(pool)
        .await?;
    // Cached remote actors 30 days after last_used_at (§5.13.2).
    sqlx::query("DELETE FROM remote_actor WHERE last_used_at < ?")
        .bind(days_ago(30))
        .execute(pool)
        .await?;
    // Host health: idle rows without failures after 30 days (§5.13.2).
    crate::db::hosts::purge_idle(pool, &days_ago(30)).await?;
    // Audit log 1 year (§5.13.2).
    crate::db::audit::purge_older_than(pool, &days_ago(365)).await?;
    // Mails: sent mail jobs 24 h (M-12 throttle window, §5.11.7), pending
    // mails 7 days, expired tokens (§5.13.2).
    sqlx::query("DELETE FROM mail_job WHERE status = 'sent' AND created_at < ?")
        .bind(days_ago(1))
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM pending_mail WHERE created_at < ?")
        .bind(days_ago(7))
        .execute(pool)
        .await?;
    crate::db::tokens::purge_expired(pool).await?;
    Ok(())
}

/// The daily retention loop; started by `serve` next to the workers.
///
/// Spec: §5.13.2, §5.7.1
pub async fn run(pool: SqlitePool, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    // First pass shortly after start, then every 24 h.
    let mut interval = tokio::time::interval(Duration::from_secs(60));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = interval.tick() => {
                if let Err(err) = cleanup(&pool).await {
                    tracing::warn!(%err, "retention run failed");
                }
            }
        }
        if interval.period() != RETENTION_INTERVAL {
            interval = tokio::time::interval(RETENTION_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The retention pass deletes only rows past their §5.13.2 retention.
    ///
    /// Spec: §5.13.2
    #[tokio::test]
    async fn cleanup_respects_retention_periods() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("test.sqlite"))
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        sqlx::query("INSERT INTO account (email, pw_hash) VALUES ('a@b.c', 'x')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO session (id_hash, account_id, expires_at) VALUES ('h1', (SELECT id FROM account LIMIT 1), '2000-01-01T00:00:00Z')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO received_activity (activity_id, received_at) VALUES ('old', '2000-01-01T00:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO received_activity (activity_id, received_at) VALUES ('new', '2999-01-01T00:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO audit_log (action, at) VALUES ('block', '2000-01-01T00:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();

        cleanup(&pool).await.unwrap();

        let (sessions,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM session")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(sessions, 0, "expired session purged");
        let (old,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM received_activity WHERE activity_id = 'old'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let (new,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM received_activity WHERE activity_id = 'new'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((old, new), (0, 1), "7-day retention on received_activity");
        let (audit,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_log")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(audit, 0, "1-year retention on audit_log");
    }
}

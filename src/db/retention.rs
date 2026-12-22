//! Daily retention job (§5.13.2): sessions until expiry, received
//! activities and inbox queue 7 days, delivery jobs `done` 24 h / `failed`
//! 7 days, tombstones 90 days, remote actors 30 days after `last_used_at`,
//! idle `host_health` rows 30 days, audit log 1 year, unverified
//! registrations 3 days, rejected registrations (slug release) 30 days.
//! Runs daily in the server process.
//!
//! Spec: §5.13.2, §5.11.1, §5.7.1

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
    // Cached remote actors 30 days after last_used_at (§5.13.2), unless a
    // live reply still needs their inbox for its Update/Delete.
    sqlx::query(
        "DELETE FROM remote_actor WHERE last_used_at < ?
         AND NOT EXISTS (
             SELECT 1 FROM note
             WHERE note.reply_to_actor_id = remote_actor.id AND note.deleted IS NULL
         )",
    )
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
    // Unverified registrations are deleted after 3 days (§5.11.1 step 2):
    // the pending actor row with its account, sessions and tokens
    // (cascades). A verified pending club waits for the admin and stays.
    sqlx::query(
        "DELETE FROM actor WHERE kind = 'group' AND status = 'pending' AND created_at < ?
         AND NOT EXISTS (
             SELECT 1 FROM account
             WHERE account.actor_id = actor.id AND account.email_verified_at IS NOT NULL
         )",
    )
    .bind(days_ago(3))
    .execute(pool)
    .await?;
    // A rejected registration is purged at rejection (§5.11.1 step 4); the
    // slug is released 30 days after the rejection (§5.3 Slugs).
    sqlx::query(
        "DELETE FROM actor WHERE kind = 'group' AND status = 'rejected' AND updated_at < ?",
    )
    .bind(days_ago(30))
    .execute(pool)
    .await?;
    // F-11 retention (§5.15.7): unpublished drafts 90 days after
    // last_seen_at, done poll jobs 24 h, failed jobs 7 days, origin mappings
    // whose object tombstone was purged above (and not seen for 90 days),
    // deleted sources without items. Runs after the tombstone purge so the
    // mappings of just-removed objects are collected in the same pass.
    crate::db::feed_import::purge_expired(pool, &now).await?;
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

        // Unverified registrations are deleted after 3 days, verified
        // pending clubs stay until the admin decides (§5.11.1 step 2).
        for (slug, age_days, verified) in [
            ("unverified-old", 4, false),
            ("unverified-new", 1, false),
            ("verified-old", 4, true),
        ] {
            sqlx::query(
                "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem, created_at)
                 VALUES ('group', ?, ?, 'x', 'pending', 'k', 'K', ?)",
            )
            .bind(slug)
            .bind(format!("https://vereine.example/v/{slug}"))
            .bind(days_ago(age_days))
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO account (actor_id, email, pw_hash, email_verified_at)
                 VALUES ((SELECT id FROM actor WHERE slug = ?), ?, 'x', ?)",
            )
            .bind(slug)
            .bind(format!("{slug}@example.org"))
            .bind(if verified {
                Some("2026-01-01T00:00:00Z".to_owned())
            } else {
                None
            })
            .execute(&pool)
            .await
            .unwrap();
        }
        // A rejected registration's slug is released 30 days after the
        // rejection (§5.3 Slugs).
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, status_reason, private_key_pem, public_key_pem, updated_at)
             VALUES ('group', 'rejected-old', 'https://vereine.example/v/rejected-old', 'x', 'rejected', 'r', 'k', 'K', ?)",
        )
        .bind(days_ago(31))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, status_reason, private_key_pem, public_key_pem, updated_at)
             VALUES ('group', 'rejected-new', 'https://vereine.example/v/rejected-new', 'x', 'rejected', 'r', 'k', 'K', ?)",
        )
        .bind(days_ago(29))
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
        let (purged,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM actor WHERE slug = 'unverified-old'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(purged, 0, "unverified registration deleted after 3 days");
        for (slug, why) in [
            ("unverified-new", "kept before 3 days"),
            ("verified-old", "verified pending club stays (§5.11.1)"),
            ("rejected-new", "rejected slug kept 30 days (§5.3)"),
        ] {
            let (kept,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM actor WHERE slug = ?")
                .bind(slug)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(kept, 1, "{why}");
        }
        let (rejected,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM actor WHERE slug = 'rejected-old'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rejected, 0, "rejected slug released after 30 days");
    }
}

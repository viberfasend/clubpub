//! Per-host delivery health (`host_health`, Q-03, ADR 0013).
//!
//! A row is created on the first host failure; a host without a row is
//! healthy. After [`DEGRADED_AFTER`] consecutive host failures the host is
//! degraded: its pending jobs wait and one probe is sent per
//! `next_probe_at` ([`probe_step`]). Seven days after `first_failure_at`
//! without success the host becomes unavailable: no new jobs are created.
//! Any success (delivery `2xx` or a validly signed inbound request) clears
//! the state and spreads the waiting jobs over 10 minutes.
//!
//! Spec: §5.6 Delivery (host health), §5.3 `host_health`

use sqlx::{SqliteExecutor, SqlitePool};
use std::time::Duration;

/// Consecutive host failures after which a host is degraded (§5.6).
///
/// Spec: §5.6 Delivery (host health: degraded)
pub const DEGRADED_AFTER: i64 = 5;

/// Time after `first_failure_at` without success after which a host is
/// unavailable (§5.6).
///
/// Spec: §5.6 Delivery (host health: unavailable)
pub const UNAVAILABLE_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);

/// Window over which waiting jobs are spread on recovery (§5.6).
///
/// Spec: §5.6 Delivery (host health: recovery)
pub const RECOVERY_SPREAD: Duration = Duration::from_secs(10 * 60);

/// Delay until the next probe of a degraded host: 1 h, then 6 h, then every
/// 24 h; `probe_count` (probes already sent) selects the step.
///
/// Spec: §5.6 Delivery (host health: degraded)
pub fn probe_step(probe_count: i64) -> Duration {
    const STEPS: [u64; 3] = [3600, 6 * 3600, 24 * 3600];
    Duration::from_secs(STEPS[probe_count.clamp(0, 2) as usize])
}

/// One `host_health` row.
///
/// Spec: §5.3 `host_health`
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct HostHealth {
    pub domain: String,
    pub consecutive_failures: i64,
    pub probe_count: i64,
    pub first_failure_at: Option<String>,
    pub last_success_at: Option<String>,
    pub next_probe_at: Option<String>,
    pub unavailable_since: Option<String>,
}

impl HostHealth {
    /// `true` once [`DEGRADED_AFTER`] consecutive host failures happened.
    ///
    /// Spec: §5.6 Delivery (host health: degraded)
    pub fn degraded(&self) -> bool {
        self.consecutive_failures >= DEGRADED_AFTER
    }
}

/// RFC 3339 (storage format, §5.3) of `base + secs`.
fn plus(base: &str, secs: u64) -> String {
    let parsed = chrono::DateTime::parse_from_rfc3339(base)
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now());
    (parsed + chrono::Duration::seconds(secs as i64))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Reads the row of `domain`, if any.
///
/// Spec: §5.3 `host_health`
pub async fn find(pool: &SqlitePool, domain: &str) -> Result<Option<HostHealth>, sqlx::Error> {
    sqlx::query_as::<_, HostHealth>("SELECT * FROM host_health WHERE domain = ?")
        .bind(domain)
        .fetch_optional(pool)
        .await
}

/// `true` if `domain` is unavailable: no new delivery jobs are created for it.
///
/// Spec: §5.6 Delivery (recipients; host health: unavailable)
pub async fn host_unavailable(
    executor: impl SqliteExecutor<'_>,
    domain: &str,
) -> Result<bool, sqlx::Error> {
    let found = sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM host_health WHERE domain = ? AND unavailable_since IS NOT NULL",
    )
    .bind(domain)
    .fetch_optional(executor)
    .await?;
    Ok(found.is_some())
}

/// Records one host failure (`5xx`, timeout, DNS, TLS or connect error) at
/// `now`: `consecutive_failures + 1`, `first_failure_at` on the first one;
/// on reaching [`DEGRADED_AFTER`] the first probe is due after
/// [`probe_step`]`(0)`; [`UNAVAILABLE_AFTER`] after `first_failure_at` the
/// host becomes unavailable. Returns the updated row.
///
/// Spec: §5.6 Delivery (host health)
pub async fn record_failure(
    pool: &SqlitePool,
    domain: &str,
    now: &str,
) -> Result<HostHealth, sqlx::Error> {
    let first_probe = plus(now, probe_step(0).as_secs());
    let unavailable_before = {
        let parsed = chrono::DateTime::parse_from_rfc3339(now)
            .map(|d| d.with_timezone(&chrono::Utc))
            .unwrap_or_else(|_| chrono::Utc::now());
        (parsed - chrono::Duration::seconds(UNAVAILABLE_AFTER.as_secs() as i64))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    // One statement, so concurrent results of the same host cannot lose an
    // increment. The CASE expressions see the row before the update.
    sqlx::query_as::<_, HostHealth>(
        "INSERT INTO host_health (domain, consecutive_failures, first_failure_at)
         VALUES (?1, 1, ?2)
         ON CONFLICT (domain) DO UPDATE SET
           consecutive_failures = consecutive_failures + 1,
           first_failure_at = COALESCE(first_failure_at, ?2),
           next_probe_at = CASE
             WHEN next_probe_at IS NULL AND consecutive_failures + 1 >= ?3 THEN ?4
             ELSE next_probe_at END,
           unavailable_since = CASE
             WHEN unavailable_since IS NULL AND first_failure_at IS NOT NULL
                  AND first_failure_at <= ?5 THEN ?2
             ELSE unavailable_since END
         RETURNING *",
    )
    .bind(domain)
    .bind(now)
    .bind(DEGRADED_AFTER)
    .bind(&first_probe)
    .bind(&unavailable_before)
    .fetch_one(pool)
    .await
}

/// Records a success for `domain` at `now` (a `2xx` delivery or a validly
/// signed inbound request): clears the failure state and sets
/// `last_success_at`. If the host was degraded, its pending jobs become due
/// at a random time within [`RECOVERY_SPREAD`]. A host without a row stays
/// without one (no write on the hot path). Returns `true` if the host was
/// degraded.
///
/// Spec: §5.6 Delivery (host health: recovery), §5.5.4
pub async fn record_success(
    pool: &SqlitePool,
    domain: &str,
    now: &str,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    let previous = sqlx::query_scalar::<_, i64>(
        "SELECT consecutive_failures FROM host_health
         WHERE domain = ? AND (consecutive_failures > 0 OR unavailable_since IS NOT NULL)",
    )
    .bind(domain)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(failures) = previous else {
        // Healthy host: only refresh `last_success_at` of an existing row
        // (keeps it from the 30-day retention while the host is active).
        sqlx::query("UPDATE host_health SET last_success_at = ? WHERE domain = ?")
            .bind(now)
            .bind(domain)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(false);
    };
    sqlx::query(
        "UPDATE host_health SET consecutive_failures = 0, probe_count = 0,
           first_failure_at = NULL, next_probe_at = NULL, unavailable_since = NULL,
           last_success_at = ?
         WHERE domain = ?",
    )
    .bind(now)
    .bind(domain)
    .execute(&mut *tx)
    .await?;
    let degraded = failures >= DEGRADED_AFTER;
    if degraded {
        // Spread the waiting jobs over the next 10 minutes (§5.6).
        sqlx::query(
            "UPDATE delivery_job
             SET next_attempt_at = strftime('%Y-%m-%dT%H:%M:%SZ', ?, '+' || (abs(random()) % ?) || ' seconds')
             WHERE host = ? AND status = 'pending'",
        )
        .bind(now)
        .bind(RECOVERY_SPREAD.as_secs() as i64)
        .bind(domain)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(degraded)
}

/// Marks a degraded host's probe as sent at `now`: `probe_count + 1` and
/// `next_probe_at = now + probe_step(probe_count)` (before incrementing), so
/// the next probe is not sent before the next step even after a crash.
///
/// Spec: §5.6 Delivery (host health: degraded, probes)
pub async fn mark_probe_sent(
    pool: &SqlitePool,
    domain: &str,
    now: &str,
) -> Result<(), sqlx::Error> {
    let Some(row) = find(pool, domain).await? else {
        return Ok(());
    };
    // The step after this probe: probe 1 → 6 h, probe 2 and later → 24 h.
    let next = plus(now, probe_step(row.probe_count + 1).as_secs());
    sqlx::query(
        "UPDATE host_health SET probe_count = probe_count + 1, next_probe_at = ? WHERE domain = ?",
    )
    .bind(next)
    .bind(domain)
    .execute(pool)
    .await?;
    Ok(())
}

/// Fails the waiting jobs of degraded hosts that are older than
/// `created_before` (3 days, §5.6 maximum job age). Waiting jobs are never
/// attempted, so the age check of a retry would not reach them.
///
/// Spec: §5.6 Delivery (maximum job age)
pub async fn fail_expired_waiting_jobs(
    pool: &SqlitePool,
    created_before: &str,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE delivery_job SET status = 'failed', last_error = 'host unavailable, job too old'
         WHERE status = 'pending' AND created_at < ?
           AND host IN (SELECT domain FROM host_health WHERE consecutive_failures >= ?)",
    )
    .bind(created_before)
    .bind(DEGRADED_AFTER)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

/// Deletes rows without failures and without activity (`last_success_at`)
/// for 30 days.
///
/// Spec: §5.13.2 (retention: host health)
pub async fn purge_idle(pool: &SqlitePool, before: &str) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "DELETE FROM host_health
         WHERE consecutive_failures = 0 AND unavailable_since IS NULL
           AND (last_success_at IS NULL OR last_success_at < ?)",
    )
    .bind(before)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("test.sqlite"))
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        (dir, pool)
    }

    #[test]
    fn probe_steps_match_spec() {
        assert_eq!(probe_step(0), Duration::from_secs(3600));
        assert_eq!(probe_step(1), Duration::from_secs(6 * 3600));
        assert_eq!(probe_step(2), Duration::from_secs(24 * 3600));
        assert_eq!(probe_step(9), Duration::from_secs(24 * 3600));
    }

    #[tokio::test]
    async fn degraded_after_five_failures_and_cleared_by_success() {
        let (_dir, pool) = pool().await;
        let now = "2026-12-14T10:00:00Z";
        for n in 1..DEGRADED_AFTER {
            let row = record_failure(&pool, "down.example", now).await.unwrap();
            assert_eq!(row.consecutive_failures, n);
            assert!(!row.degraded());
            assert_eq!(row.next_probe_at, None);
        }
        let row = record_failure(&pool, "down.example", now).await.unwrap();
        assert!(row.degraded());
        assert_eq!(row.first_failure_at.as_deref(), Some(now));
        assert_eq!(row.next_probe_at.as_deref(), Some("2026-12-14T11:00:00Z"));

        // Probes: 1 h, then 6 h, then 24 h.
        mark_probe_sent(&pool, "down.example", "2026-12-14T11:00:00Z")
            .await
            .unwrap();
        let row = find(&pool, "down.example").await.unwrap().unwrap();
        assert_eq!(row.probe_count, 1);
        assert_eq!(row.next_probe_at.as_deref(), Some("2026-12-14T17:00:00Z"));
        mark_probe_sent(&pool, "down.example", "2026-12-14T17:00:00Z")
            .await
            .unwrap();
        let row = find(&pool, "down.example").await.unwrap().unwrap();
        assert_eq!(row.next_probe_at.as_deref(), Some("2026-12-15T17:00:00Z"));

        assert!(
            record_success(&pool, "down.example", "2026-12-15T17:00:00Z")
                .await
                .unwrap()
        );
        let row = find(&pool, "down.example").await.unwrap().unwrap();
        assert_eq!(row.consecutive_failures, 0);
        assert_eq!(row.probe_count, 0);
        assert_eq!(row.first_failure_at, None);
        assert_eq!(row.next_probe_at, None);
        assert_eq!(row.last_success_at.as_deref(), Some("2026-12-15T17:00:00Z"));
        // A healthy host without a row gets none.
        assert!(!record_success(&pool, "fine.example", now).await.unwrap());
        assert!(find(&pool, "fine.example").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn unavailable_seven_days_after_first_failure() {
        let (_dir, pool) = pool().await;
        record_failure(&pool, "gone.example", "2026-12-01T10:00:00Z")
            .await
            .unwrap();
        let row = record_failure(&pool, "gone.example", "2026-12-08T09:59:59Z")
            .await
            .unwrap();
        assert_eq!(row.unavailable_since, None, "not yet 7 days");
        assert!(!host_unavailable(&pool, "gone.example").await.unwrap());
        let row = record_failure(&pool, "gone.example", "2026-12-08T10:00:00Z")
            .await
            .unwrap();
        assert_eq!(
            row.unavailable_since.as_deref(),
            Some("2026-12-08T10:00:00Z")
        );
        assert!(host_unavailable(&pool, "gone.example").await.unwrap());
        // Recovery by an inbound request clears it.
        record_success(&pool, "gone.example", "2026-12-09T10:00:00Z")
            .await
            .unwrap();
        assert!(!host_unavailable(&pool, "gone.example").await.unwrap());
    }

    #[tokio::test]
    async fn idle_rows_are_purged_after_30_days() {
        let (_dir, pool) = pool().await;
        record_failure(&pool, "a.example", "2026-10-01T10:00:00Z")
            .await
            .unwrap();
        record_failure(&pool, "b.example", "2026-10-01T10:00:00Z")
            .await
            .unwrap();
        record_success(&pool, "b.example", "2026-10-02T10:00:00Z")
            .await
            .unwrap();
        // a.example still has a failure: kept; b.example idle: deleted.
        assert_eq!(purge_idle(&pool, "2026-11-14T10:00:00Z").await.unwrap(), 1);
        assert!(find(&pool, "a.example").await.unwrap().is_some());
        assert!(find(&pool, "b.example").await.unwrap().is_none());
    }
}

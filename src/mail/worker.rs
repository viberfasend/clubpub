//! Background worker of the mail queue (`mail_job`, §5.11.7, ADR 0019).
//!
//! Sends due jobs via the configured transport (`[smtp]`, §5.11.7): a
//! failed send is retried 3 times over 30 minutes (after 1, 5 and 24
//! minutes); after the third retry the failure is logged **without the
//! address** (§5.7.3), the mail is kept as a `pending_mail` row and the job
//! is removed. Successful jobs keep status `sent` for 24 h (so the M-12
//! throttle survives a restart) and are purged by the retention job
//! (§5.13.2). If `[smtp]` was removed while jobs were queued, they are
//! moved to `pending_mail`. The worker runs beside the delivery worker and
//! respects graceful shutdown (§5.7.1).
//!
//! Spec: §5.11.7, §5.7.1, §5.13.2, ADR 0019

use crate::db::models::MailJob;
use crate::federation::FedData;
use crate::mail::{transport_of, MailId, OutgoingMail};
use crate::state::AppState;
use activitypub_federation::config::FederationConfig;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How many due jobs one run processes at most.
///
/// Spec: §5.11.7
pub const BATCH_LIMIT: i64 = 64;

/// A job is given up after this many attempts: the initial send plus 3
/// retries (§5.11.7: "retried 3 times over 30 minutes").
///
/// Spec: §5.11.7
pub const MAX_ATTEMPTS: i64 = 4;

/// Retry schedule of §5.11.7: after the 1st, 2nd and 3rd failed attempt.
///
/// Spec: §5.11.7
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(24 * 60),
];

/// Wait before the next attempt after `failed_attempts` failed attempts:
/// 1, 5 and 24 minutes (§5.11.7 – 3 retries over 30 minutes); `None` after
/// the third retry: the mail is given up and kept as `pending_mail`.
///
/// Spec: §5.11.7
pub fn retry_delay(failed_attempts: i64) -> Option<Duration> {
    RETRY_DELAYS
        .get(failed_attempts.saturating_sub(1) as usize)
        .copied()
        .filter(|_| failed_attempts < MAX_ATTEMPTS)
}

/// RFC 3339 UTC now (storage convention §5.3).
fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// RFC 3339 UTC now + `duration`.
fn in_str(duration: Duration) -> String {
    (chrono::Utc::now() + chrono::Duration::from_std(duration).unwrap_or_default())
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Short error text for the `last_error` column (never logged; addresses
/// live only in `mail_job`/`pending_mail`, §5.7.3).
fn error_class(err: &anyhow::Error) -> String {
    let text = err.to_string();
    text.chars().take(200).collect()
}

/// Sends all due jobs. Returns the number of processed jobs.
///
/// Spec: §5.11.7
pub async fn process_due_jobs(data: &FedData) -> Result<usize, sqlx::Error> {
    let jobs: Vec<MailJob> = sqlx::query_as(
        "SELECT * FROM mail_job WHERE status = 'pending' AND next_attempt_at <= ?
         ORDER BY next_attempt_at LIMIT ?",
    )
    .bind(now_str())
    .bind(BATCH_LIMIT)
    .fetch_all(&data.db)
    .await?;
    let count = jobs.len();
    for job in jobs {
        // The CHECK constraint of §5.3 limits `kind` to m01–m12; a value
        // outside it cannot come from this codebase and is dropped.
        let Some(kind) = MailId::from_kind(&job.kind) else {
            tracing::warn!(kind = %job.kind, "unknown mail kind, job dropped");
            sqlx::query("DELETE FROM mail_job WHERE id = ?")
                .bind(job.id)
                .execute(&data.db)
                .await?;
            continue;
        };
        let mail = OutgoingMail {
            kind,
            to: job.to_address.clone(),
            subject: job.subject.clone(),
            body: job.body.clone(),
        };
        let Some(transport) = transport_of(data) else {
            // [smtp] was removed while jobs were queued: keep the mail for
            // the admin (§5.11.1).
            give_up(data, &job).await?;
            continue;
        };
        match transport.send(&mail).await {
            Ok(()) => {
                sqlx::query("UPDATE mail_job SET status = 'sent' WHERE id = ?")
                    .bind(job.id)
                    .execute(&data.db)
                    .await?;
            }
            Err(err) => {
                let failed = job.attempts + 1;
                match retry_delay(failed) {
                    Some(delay) => {
                        sqlx::query(
                            "UPDATE mail_job SET attempts = ?, next_attempt_at = ?, last_error = ?
                             WHERE id = ?",
                        )
                        .bind(failed)
                        .bind(in_str(delay))
                        .bind(error_class(&err))
                        .bind(job.id)
                        .execute(&data.db)
                        .await?;
                    }
                    None => {
                        // §5.11.7: logged without the address, kept as
                        // pending_mail. The error text goes to the row.
                        tracing::warn!(
                            kind = %job.kind,
                            "mail send failed 3 times, kept as pending_mail (§5.11.7)"
                        );
                        give_up(data, &job).await?;
                    }
                }
            }
        }
    }
    Ok(count)
}

/// Gives a job up (§5.11.7): the mail becomes a `pending_mail` row (shown to
/// the admin, §5.10.3) and the job is removed – in one transaction, so no
/// mail is lost or kept twice.
///
/// Spec: §5.11.7, §5.11.1
async fn give_up(data: &FedData, job: &MailJob) -> Result<(), sqlx::Error> {
    let mut tx = crate::db::begin_write(&data.db).await?;
    sqlx::query("INSERT INTO pending_mail (kind, to_address, subject, body) VALUES (?, ?, ?, ?)")
        .bind(&job.kind)
        .bind(&job.to_address)
        .bind(&job.subject)
        .bind(&job.body)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM mail_job WHERE id = ?")
        .bind(job.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// The mail worker loop; started by `serve` beside the delivery worker and
/// stopped by the shutdown channel (§5.7.1 graceful shutdown).
///
/// Spec: §5.11.7, §5.7.1
pub async fn run_with_shutdown(
    federation: FederationConfig<AppState>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        let ms = federation.mail_poll_ms.load(Ordering::Relaxed);
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = tokio::time::sleep(Duration::from_millis(ms)) => {
                let data = federation.to_request_data();
                match process_due_jobs(&data).await {
                    Ok(0) => {}
                    Ok(sent) => tracing::debug!(sent, "mails processed"),
                    Err(err) => tracing::warn!(%err, "mail worker run failed"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec: §5.11.7 – the retry schedule is 1, 5 and 24 minutes (3
    /// retries over 30 minutes), then the mail is given up.
    #[test]
    fn retry_schedule_is_1_5_24_minutes() {
        assert_eq!(retry_delay(1), Some(Duration::from_secs(60)));
        assert_eq!(retry_delay(2), Some(Duration::from_secs(5 * 60)));
        assert_eq!(retry_delay(3), Some(Duration::from_secs(24 * 60)));
        assert_eq!(retry_delay(4), None, "given up after 3 retries");
        assert_eq!(retry_delay(9), None);
        // The three retries span 30 minutes (1 + 5 + 24).
        let total: u64 = [1, 2, 3]
            .iter()
            .map(|a| retry_delay(*a).unwrap().as_secs())
            .sum();
        assert_eq!(total, 30 * 60, "3 retries over 30 minutes");
    }
}

//! Background worker of the delivery queue (`delivery_job`, ADR 0004).
//!
//! Each run claims due jobs (`next_attempt_at = now + 2 min`, §5.6 claiming),
//! signs the payload with the signing actor's key (draft-cavage [Conv],
//! `sign_outgoing`) and POSTs it to exactly one inbox per job with a 5 s
//! connect and 10 s total timeout. The response is classified per §5.6:
//! 2xx → `done`; `410` → `failed` and the actor's follower rows with that
//! personal inbox are deleted; other 4xx → `failed`; 408/425/429 → retry
//! honoring `Retry-After` (cap 24 h); 5xx and network/timeout/DNS/TLS/connect
//! errors → retry. Retries follow the schedule with ±20 % jitter, `failed`
//! after attempt 10 or when the job is older than 3 days. Concurrency is
//! limited per `[limits]` (default 16 jobs globally and 2 per host,
//! §5.7.2). A daily cleanup deletes `done`
//! jobs older than 24 h and `failed` jobs older than 7 days.
//!
//! Host health (ADR 0013, `db::hosts`): a `5xx` or network error counts as a
//! host failure, a `2xx` as a host success; other results are neutral. Jobs
//! of a degraded host wait (`list_due_jobs`), its probe advances
//! `next_probe_at` when claimed, and waiting jobs older than 3 days are
//! failed on every poll.
//!
//! Spec: §5.6 Delivery, ADR 0004, ADR 0013

use crate::db::actors::find_actor_by_id;
use crate::db::blocks::domain_blocked;
use crate::db::hosts;
use crate::db::queue::{
    claim_job, cleanup_inbox, cleanup_jobs, delete_followers_by_inbox, list_due_jobs,
    mark_job_done, mark_job_failed, mark_job_retry,
};
use crate::error::{Error, Result};
use crate::federation::remote_actor::now_rfc3339;
use crate::federation::signatures::sign_outgoing;
use crate::federation::FedData;
use crate::state::AppState;
use activitypub_federation::config::FederationConfig;
use base64::engine::general_purpose::STANDARD as Base64;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;
use url::Url;

/// Connect timeout for one delivery (§5.6).
///
/// Spec: §5.6 Delivery (timeouts)
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Total timeout for one delivery (§5.6).
///
/// Spec: §5.6 Delivery (timeouts)
pub const TOTAL_TIMEOUT: Duration = Duration::from_secs(10);

/// Claim window: a claimed job becomes due again after 2 min (§5.6).
///
/// Spec: §5.6 Delivery (claiming)
pub const CLAIM_WINDOW: Duration = Duration::from_secs(2 * 60);

/// A job is `failed` after this many attempts (§5.6).
///
/// Spec: §5.6 Delivery (retry schedule)
pub const MAX_ATTEMPTS: i64 = 10;

/// A job older than this is `failed` (§5.6).
///
/// Spec: §5.6 Delivery (max job age)
pub const MAX_JOB_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// Cap for a `Retry-After` honored on 408/425/429 (§5.6).
///
/// Spec: §5.6 Delivery (classification)
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// How many due jobs one run processes at most.
///
/// Spec: §5.6 Delivery
pub const BATCH_LIMIT: i64 = 64;

/// Interval between cleanup runs.
const CLEANUP_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The retry schedule: delay before attempt `n` (1-based) in seconds –
/// 0, 1 min, 5 min, 15 min, 1 h, 3 h, 6 h, 12 h, 24 h, 24 h; after attempt 10
/// the job is `failed`.
///
/// Spec: §5.6 Delivery (retry schedule)
pub fn retry_delay(attempt: i64) -> Duration {
    const SCHEDULE: [u64; 10] = [0, 60, 300, 900, 3600, 10800, 21600, 43200, 86400, 86400];
    let index = (attempt - 1).clamp(0, 9) as usize;
    Duration::from_secs(SCHEDULE[index])
}

/// Applies ±20 % jitter to `delay` (deterministic pseudo-random from the
/// current time, no extra dependency).
///
/// Spec: §5.6 Delivery (retry schedule, ±20 % jitter)
pub fn jitter(delay: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() % 1000)
        .unwrap_or(0);
    let factor = 0.8 + 0.4 * (nanos as f64 / 1000.0);
    delay.mul_f64(factor)
}

/// Outcome of one delivery attempt.
///
/// Spec: §5.6 Delivery (classification table)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryOutcome {
    /// 2xx – delivered.
    Done,
    /// 410 or other permanent 4xx – `failed` (`purge_followers` on 410
    /// from a personal inbox).
    Failed { purge_followers: bool },
    /// 408/425/429 with `Retry-After`, or 5xx/network – retry; `Some` =
    /// honored `Retry-After` (already capped at 24 h), `None` = schedule.
    Retry(Option<Duration>),
}

/// Classifies an HTTP status (or a network error) per the §5.6 table.
///
/// Spec: §5.6 Delivery (classification)
pub fn classify(status: Option<u16>, retry_after: Option<Duration>) -> DeliveryOutcome {
    let Some(s) = status else {
        // Timeout, DNS, TLS, connect and other network errors → retry.
        return DeliveryOutcome::Retry(None);
    };
    if (200..300).contains(&s) {
        return DeliveryOutcome::Done;
    }
    if s == 410 {
        return DeliveryOutcome::Failed {
            purge_followers: true,
        };
    }
    if matches!(s, 408 | 425 | 429) {
        // Without `Retry-After` the normal schedule applies; never retry at once.
        return DeliveryOutcome::Retry(retry_after.map(|d| d.min(MAX_RETRY_AFTER)));
    }
    if (300..400).contains(&s) {
        // Redirects are not followed for deliveries (§5.6): permanent failure.
        return DeliveryOutcome::Failed {
            purge_followers: false,
        };
    }
    if (400..500).contains(&s) {
        return DeliveryOutcome::Failed {
            purge_followers: false,
        };
    }
    DeliveryOutcome::Retry(None) // 5xx
}

/// What one delivery result means for the target host (§5.6 host health).
///
/// Spec: §5.6 Delivery (host health)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostSignal {
    /// `2xx`: clears the host's failure state.
    Success,
    /// `5xx`, timeout, DNS, TLS or connect error.
    Failure,
    /// Everything else (`3xx`, `4xx` incl. 408/425/429, or no request sent):
    /// the host is not penalised and not cleared.
    Neutral,
}

/// Maps an HTTP status (or `None` for a network error) to a [`HostSignal`].
///
/// Spec: §5.6 Delivery (host health: definition of a host failure)
pub fn host_signal(status: Option<u16>) -> HostSignal {
    match status {
        None => HostSignal::Failure,
        Some(s) if (200..300).contains(&s) => HostSignal::Success,
        Some(s) if (500..600).contains(&s) => HostSignal::Failure,
        Some(_) => HostSignal::Neutral,
    }
}

/// Parses the `Retry-After` header (seconds or HTTP date) [Conv].
///
/// Spec: §5.6 Delivery (classification: 408/425/429)
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    if let Ok(secs) = value.trim().parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let date = httpdate::parse_http_date(value.trim()).ok()?;
    let secs = date.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(secs.saturating_sub(now)))
}

/// Runs forever: polls `delivery_job` with the interval from
/// [`AppState::delivery_poll_ms`], processes due jobs and cleans up daily.
///
/// Spec: §5.6 Delivery, ADR 0004
pub async fn run(federation: FederationConfig<AppState>) {
    let (_tx, rx) = tokio::sync::watch::channel(false);
    run_with_shutdown(federation, rx).await
}

/// Same as [`run`], but stops when `shutdown` becomes `true` (graceful
/// shutdown, §5.7.1/§5.6: stop claiming, wait up to 15 s for requests in
/// flight).
///
/// Spec: §5.6 Delivery, §5.7.1, ADR 0004
pub async fn run_with_shutdown(
    federation: FederationConfig<AppState>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut last_cleanup = Instant::now();
    loop {
        let ms = federation.delivery_poll_ms.load(Ordering::Relaxed);
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = tokio::time::sleep(Duration::from_millis(ms)) => {
                let data = federation.to_request_data();
                // Coalesced event updates first (§5.11.3): enqueue Update{Event} for
                // due events, then deliver everything that is due.
                if let Err(err) = crate::domain::events::process_due_federation(&data).await {
                    tracing::warn!(%err, "federation coalescing run failed");
                }
                match process_due_jobs(&data).await {
                    Ok(0) => {}
                    Ok(sent) => tracing::debug!(sent, "deliveries processed"),
                    Err(err) => tracing::warn!(%err, "delivery run failed"),
                }
                if last_cleanup.elapsed() >= CLEANUP_INTERVAL {
                    last_cleanup = Instant::now();
                    if let Err(err) = cleanup(&data).await {
                        tracing::warn!(%err, "delivery cleanup failed");
                    }
                }
            }
        }
    }
}

/// Daily cleanup: `done` jobs older than 24 h, `failed` older than 7 days,
/// `received_activity`/`inbox_queue` older than 7 days (§5.13).
///
/// Spec: §5.6 Delivery (cleanup), §5.13
pub async fn cleanup(data: &FedData) -> Result<()> {
    let now = chrono::Utc::now();
    let done_before = (now - chrono::Duration::hours(24))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let failed_before = (now - chrono::Duration::days(7))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let week_before = (now - chrono::Duration::days(7))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    cleanup_jobs(&data.db, &done_before, &failed_before).await?;
    cleanup_inbox(&data.db, &week_before).await?;
    Ok(())
}

/// Claims and delivers all due jobs. Returns the number of processed jobs.
///
/// Spec: §5.6 Delivery (claiming, signing, timeouts, classification, retry)
pub async fn process_due_jobs(data: &FedData) -> Result<usize> {
    let now = now_rfc3339();
    // §5.6 maximum job age: waiting jobs of degraded hosts are never
    // attempted, so they are failed here once older than 3 days.
    let expired_before = add_seconds(&now, -(MAX_JOB_AGE.as_secs() as i64));
    hosts::fail_expired_waiting_jobs(&data.db, &expired_before).await?;
    let jobs = list_due_jobs(&data.db, &now, BATCH_LIMIT).await?;
    if jobs.is_empty() {
        return Ok(0);
    }
    // Concurrency from `[limits]` (§5.7.2, §5.6).
    let global = Arc::new(Semaphore::new(data.config.limits.delivery_concurrency));
    let hosts: Arc<Mutex<HashMap<String, Arc<Semaphore>>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut handles = Vec::new();
    for job in jobs {
        // Claim: attempts + 1, due again after the claim window (§5.6).
        let claimed_until = add_seconds(&now, CLAIM_WINDOW.as_secs() as i64);
        claim_job(&data.db, &job, &claimed_until).await?;
        let host = job_host(&job);
        // A job of a degraded host is only listed as its probe (§5.6).
        if let Some(health) = hosts::find(&data.db, &host).await? {
            if health.degraded() {
                hosts::mark_probe_sent(&data.db, &host, &now).await?;
            }
        }
        let host_sem =
            {
                let mut map = hosts.lock().expect("hosts lock");
                Arc::clone(map.entry(host).or_insert_with(|| {
                    Arc::new(Semaphore::new(data.config.limits.delivery_per_host))
                }))
            };
        let data = data.reset_request_count();
        let global = Arc::clone(&global);
        handles.push(tokio::spawn(async move {
            let _global_permit = global.acquire_owned().await;
            let _host_permit = host_sem.acquire_owned().await;
            deliver_one(&data, &job).await;
        }));
    }
    let mut processed = 0;
    for handle in handles {
        match handle.await {
            Ok(()) => processed += 1,
            Err(err) => tracing::warn!(%err, "delivery task panicked"),
        }
    }
    Ok(processed)
}

/// Delivers one claimed job: sign with the actor's key, POST to the one
/// inbox, classify, and update the job row.
///
/// Spec: §5.6 Delivery
async fn deliver_one(data: &FedData, job: &crate::db::models::DeliveryJob) {
    let result = deliver(data, job).await;
    let now = now_rfc3339();
    if let Ok((_, signal)) = &result {
        record_host_signal(data, &job_host(job), *signal, &now).await;
    }
    match result {
        Ok((outcome, _)) => match outcome {
            DeliveryOutcome::Done => {
                let _ = mark_job_done(&data.db, job.id).await;
                maybe_clear_private_key(data, job).await;
            }
            DeliveryOutcome::Failed { purge_followers } => {
                if purge_followers {
                    if let Err(err) = delete_followers_by_inbox(&data.db, &job.inbox_url).await {
                        tracing::warn!(%err, "could not purge followers on 410");
                    }
                }
                let _ = mark_job_failed(&data.db, job.id, "delivery rejected (4xx)").await;
                maybe_clear_private_key(data, job).await;
            }
            DeliveryOutcome::Retry(retry_after) => {
                schedule_retry(data, job, &now, retry_after, "delivery failed, retrying").await;
            }
        },
        Err(err) => {
            tracing::debug!(job = job.id, %err, "delivery error");
            schedule_retry(data, job, &now, None, &err.to_string()).await;
        }
    }
}

/// After a job is marked `done` or `failed`, checks whether all jobs of the
/// same activity are finished. If so, and the signing actor is `deleted`,
/// removes the private key (§5.6: "The key pair is kept until all jobs of
/// this activity are finished, then the private key is removed"; §5.11.5).
///
/// Spec: §5.6 Delivery, §5.11.5 Moderation
pub async fn maybe_clear_private_key(data: &FedData, job: &crate::db::models::DeliveryJob) {
    let Some(activity_id) = &job.activity_id else {
        return;
    };
    // Are there still pending jobs of this activity?
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM delivery_job WHERE activity_id = ? AND status = 'pending'",
    )
    .bind(activity_id)
    .fetch_one(&data.db)
    .await
    .unwrap_or(0);
    if pending > 0 {
        return;
    }
    // All jobs of this activity are finished. If the actor is deleted,
    // remove the private key (§5.6).
    if let Ok(Some(actor)) = find_actor_by_id(&data.db, job.actor_id).await {
        if actor.status == "deleted" && actor.private_key_pem.is_some() {
            if let Err(err) = sqlx::query("UPDATE actor SET private_key_pem = NULL WHERE id = ?")
                .bind(actor.id)
                .execute(&data.db)
                .await
            {
                tracing::warn!(%err, actor_id = actor.id, "could not clear private key");
            }
        }
    }
}

/// Lowercased host of the job's inbox without port (`delivery_job.host`, or
/// parsed from `inbox_url` for legacy rows) – the `host_health` key.
///
/// Spec: §5.6 Delivery (host health), §5.3 `delivery_job.host`
fn job_host(job: &crate::db::models::DeliveryJob) -> String {
    job.host
        .clone()
        .or_else(|| {
            Url::parse(&job.inbox_url)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.to_lowercase()))
        })
        .unwrap_or_default()
}

/// Updates `host_health` for one delivery result (§5.6 host health).
///
/// Spec: §5.6 Delivery (host health)
async fn record_host_signal(data: &FedData, host: &str, signal: HostSignal, now: &str) {
    if host.is_empty() {
        return;
    }
    let result = match signal {
        HostSignal::Success => hosts::record_success(&data.db, host, now).await.map(|was| {
            if was {
                tracing::info!(host, "host recovered, waiting deliveries released");
            }
        }),
        HostSignal::Failure => hosts::record_failure(&data.db, host, now).await.map(|row| {
            if row.consecutive_failures == hosts::DEGRADED_AFTER {
                tracing::warn!(host, "host degraded, deliveries wait for the probe");
            }
        }),
        HostSignal::Neutral => Ok(()),
    };
    if let Err(err) = result {
        tracing::warn!(host, %err, "could not update host health");
    }
}

/// Schedules the next attempt (or `failed` after attempt 10 / 3 days old).
///
/// Spec: §5.6 Delivery (retry schedule)
async fn schedule_retry(
    data: &FedData,
    job: &crate::db::models::DeliveryJob,
    now: &str,
    retry_after: Option<Duration>,
    error: &str,
) {
    // The claim incremented attempts in the DB; the in-memory row is pre-claim.
    let attempt = job.attempts + 1;
    let created = chrono::DateTime::parse_from_rfc3339(&job.created_at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now());
    let age = chrono::Utc::now() - created;
    if attempt >= MAX_ATTEMPTS || age > chrono::Duration::from_std(MAX_JOB_AGE).unwrap_or_default()
    {
        let _ = mark_job_failed(&data.db, job.id, error).await;
        maybe_clear_private_key(data, job).await;
        return;
    }
    let delay = match retry_after {
        Some(d) => d,
        None => jitter(retry_delay(attempt + 1)),
    };
    let retry_at = add_seconds(now, delay.as_secs() as i64);
    let _ = mark_job_retry(&data.db, job.id, &retry_at, error).await;
}

/// Signs and sends one job; classifies the response and its meaning for the
/// host. Blocked domains and non-`https` inboxes (unless debug) are rejected
/// without a request (host signal neutral).
///
/// Spec: §5.6 Delivery (signing, timeouts, classification, host health), §5.12
async fn deliver(
    data: &FedData,
    job: &crate::db::models::DeliveryJob,
) -> Result<(DeliveryOutcome, HostSignal)> {
    let refused = (
        DeliveryOutcome::Failed {
            purge_followers: false,
        },
        HostSignal::Neutral,
    );
    let actor = find_actor_by_id(&data.db, job.actor_id)
        .await?
        .ok_or(Error::NotFound)?;
    let Some(private_key_pem) = actor.private_key_pem.clone() else {
        return Ok(refused);
    };
    let inbox = Url::parse(&job.inbox_url)
        .map_err(|err| Error::BadRequest(format!("bad inbox url: {err}")))?;
    let host = match inbox.port() {
        Some(port) => format!("{}:{}", inbox.host_str().unwrap_or(""), port),
        None => inbox.host_str().unwrap_or("").to_owned(),
    };
    // §5.12: blocked domains are not contacted; non-https only in debug.
    if domain_blocked(&data.db, inbox.host_str().unwrap_or("")).await? {
        return Ok(refused);
    }
    if let Err(reason) =
        crate::federation::verifier::check_delivery_target(&inbox, data.config.debug).await
    {
        tracing::warn!(job = job.id, %reason, "delivery target refused");
        return Ok(refused);
    }
    let mut path = inbox.path().to_owned();
    if let Some(query) = inbox.query() {
        path.push('?');
        path.push_str(query);
    }
    let payload = job.payload.as_bytes();
    let key_id = format!("{}#main-key", actor.ap_id);
    // One Date value for the header and the signature, so they cannot diverge.
    let date = httpdate::fmt_http_date(SystemTime::now());
    let signature = sign_outgoing(
        &axum::http::Method::POST,
        &path,
        &host,
        payload,
        &private_key_pem,
        &key_id,
        &date,
    )?;
    let digest = format!("SHA-256={}", Base64.encode(Sha256::digest(payload)));

    let client = &data.delivery_client;
    let request = client
        .post(inbox.clone())
        .header("content-type", "application/activity+json")
        .header("host", &host)
        .header("date", &date)
        .header("digest", digest)
        .header("signature", signature)
        .body(payload.to_vec())
        .build()
        .map_err(|err| Error::Internal(anyhow::anyhow!("build request: {err}")))?;
    let response = client.execute(request).await;
    match response {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(parse_retry_after);
            Ok((
                classify(Some(status), retry_after),
                host_signal(Some(status)),
            ))
        }
        // Timeout, DNS, TLS, connect and other network errors → retry and a
        // host failure (§5.6).
        Err(_) => Ok((classify(None, None), host_signal(None))),
    }
}

/// Adds `secs` to an RFC 3339 timestamp (storage format, §5.3).
/// Builds the HTTP client for deliveries: connect timeout 5 s, total 10 s,
/// no redirects (redirect targets could not be checked, §5.12), and the
/// [`SafeResolver`] that pins connections to SSRF-checked addresses
/// (disabled with `debug = true`).
///
/// Spec: §5.6 Delivery (timeouts, redirects), §5.12 SSRF protection
pub fn delivery_client(debug: bool) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(std::sync::Arc::new(
            crate::federation::verifier::SafeResolver::new(debug),
        ))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn add_seconds(rfc3339: &str, secs: i64) -> String {
    let parsed = chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now());
    (parsed + chrono::Duration::seconds(secs))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_table_matches_spec() {
        assert_eq!(classify(Some(200), None), DeliveryOutcome::Done);
        assert_eq!(classify(Some(202), None), DeliveryOutcome::Done);
        assert_eq!(
            classify(Some(410), None),
            DeliveryOutcome::Failed {
                purge_followers: true
            }
        );
        assert_eq!(
            classify(Some(400), None),
            DeliveryOutcome::Failed {
                purge_followers: false
            }
        );
        assert_eq!(
            classify(Some(404), None),
            DeliveryOutcome::Failed {
                purge_followers: false
            }
        );
        assert_eq!(
            classify(Some(429), Some(Duration::from_secs(120))),
            DeliveryOutcome::Retry(Some(Duration::from_secs(120)))
        );
        // Retry-After capped at 24 h.
        assert_eq!(
            classify(Some(429), Some(Duration::from_secs(48 * 3600))),
            DeliveryOutcome::Retry(Some(MAX_RETRY_AFTER))
        );
        // Without Retry-After the normal schedule applies (no immediate retry).
        assert_eq!(classify(Some(408), None), DeliveryOutcome::Retry(None));
        assert_eq!(classify(Some(425), None), DeliveryOutcome::Retry(None));
        assert_eq!(classify(Some(429), None), DeliveryOutcome::Retry(None));
        // Redirects are not followed: permanent failure.
        assert_eq!(
            classify(Some(302), None),
            DeliveryOutcome::Failed {
                purge_followers: false
            }
        );
        assert_eq!(classify(Some(500), None), DeliveryOutcome::Retry(None));
        assert_eq!(classify(Some(503), None), DeliveryOutcome::Retry(None));
        assert_eq!(classify(None, None), DeliveryOutcome::Retry(None)); // timeout/network
    }

    #[test]
    fn host_signal_matches_spec() {
        assert_eq!(host_signal(Some(200)), HostSignal::Success);
        assert_eq!(host_signal(Some(202)), HostSignal::Success);
        assert_eq!(host_signal(Some(500)), HostSignal::Failure);
        assert_eq!(host_signal(Some(503)), HostSignal::Failure);
        assert_eq!(host_signal(None), HostSignal::Failure); // timeout/network
        for neutral in [301, 400, 404, 408, 410, 425, 429] {
            assert_eq!(host_signal(Some(neutral)), HostSignal::Neutral, "{neutral}");
        }
    }

    #[test]
    fn retry_schedule_matches_spec() {
        let expected = [0, 60, 300, 900, 3600, 10800, 21600, 43200, 86400, 86400];
        for (i, secs) in expected.iter().enumerate() {
            assert_eq!(
                retry_delay(i as i64 + 1),
                Duration::from_secs(*secs),
                "attempt {}",
                i + 1
            );
        }
        assert_eq!(retry_delay(11), Duration::from_secs(86400));
    }

    #[test]
    fn jitter_stays_within_20_percent() {
        let base = Duration::from_secs(60);
        for _ in 0..100 {
            let j = jitter(base);
            assert!(j >= Duration::from_millis(48_000), "{j:?}");
            assert!(j <= Duration::from_millis(72_000), "{j:?}");
        }
    }

    #[test]
    fn retry_after_parsing() {
        assert_eq!(parse_retry_after("120"), Some(Duration::from_secs(120)));
        assert!(parse_retry_after("not a date").is_none());
        let future = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(300));
        let parsed = parse_retry_after(&future).expect("http date");
        assert!(parsed <= Duration::from_secs(300) && parsed > Duration::from_secs(250));
    }
}

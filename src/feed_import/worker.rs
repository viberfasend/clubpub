//! Durable poll worker for active feed sources (§5.15.4). Each pass repairs
//! missing jobs (a crash between activation/finish and enqueue must not stop
//! polling), lists due jobs, claims them for 120 s and polls with at most 2
//! fetches at once in total and 1 per host. Conditional GET with the stored
//! validators; `304` schedules the next poll without changing items. Items
//! are imported one transaction each with the same `now`; validators are
//! stored only after all items are processed, and `mark_poll_done` +
//! `enqueue_poll_job` commit together. Retryable errors back off after
//! 1 min, 5 min, 15 min, 1 h, 6 h, 24 h by attempt (or a longer
//! `Retry-After`); after the last step, and at once for permanent errors,
//! the job fails and the source becomes `error`. One broken source or item
//! never stops the others. Feed URLs, bodies and feed text are never logged:
//! log fields carry source id, `url_hash` and error codes only.
//!
//! Spec: §5.15.4 Polling, identity and changes, §5.15.7, §5.12

use crate::db::feed_import::{
    self, claim_poll_job, enqueue_poll_job, list_active_sources_without_job, list_due_poll_jobs,
    mark_poll_done, mark_poll_failed, mark_poll_retry, record_poll_failure, record_poll_success,
    FeedPollJob, FeedSource,
};
use crate::federation::FedData;
use crate::feed_import::{
    fetch_feed, import_item, parse_feed, FeedLimits, FetchOutcome, ImportError, ImportMode,
};
use crate::state::AppState;
use activitypub_federation::config::FederationConfig;
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;

/// Claim window: a claimed job becomes due again after 120 s (crash
/// recovery, §5.15.4).
///
/// Spec: §5.15.4
pub const CLAIM_WINDOW: Duration = Duration::from_secs(120);

/// At most 2 fetches at once in total (§5.15.4).
///
/// Spec: §5.15.4
pub const MAX_GLOBAL_FETCHES: usize = 2;

/// At most 1 fetch per host at once (§5.15.4).
///
/// Spec: §5.15.4
pub const MAX_PER_HOST_FETCHES: usize = 1;

/// How many due jobs one pass processes at most.
///
/// Spec: §5.15.4
const BATCH_LIMIT: i64 = 64;

/// The retry schedule by attempt (1-based): 1 min, 5 min, 15 min, 1 h, 6 h,
/// 24 h; `None` after the last step – the job fails then (§5.15.4).
///
/// Spec: §5.15.4 (backoff)
pub fn poll_retry_delay(attempt: i64) -> Option<Duration> {
    const SCHEDULE: [u64; 6] = [60, 300, 900, 3600, 21600, 86400];
    SCHEDULE
        .get(attempt.saturating_sub(1).max(0) as usize)
        .map(|secs| Duration::from_secs(*secs))
}

/// Adds up to 10 % jitter (§5.15.4: polling uses jitter; deterministic
/// pseudo-random from the current time, no extra dependency).
fn jitter_up_to_10_percent(delay: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() % 1000)
        .unwrap_or(0);
    delay.mul_f64(1.0 + 0.1 * (nanos as f64 / 1000.0))
}

/// The next poll time: the larger of the source's interval and the feed's
/// hint (capped at 24 h), plus up to 10 % jitter (§5.15.4).
///
/// Spec: §5.15.4 (`ttl`/syndication hints)
fn next_poll_at(source: &FeedSource, hint_minutes: Option<u32>, now: DateTime<Utc>) -> String {
    let hint_secs = i64::from(hint_minutes.unwrap_or(0)) * 60;
    let base_secs = source
        .poll_interval_seconds
        .max(hint_secs.min(86_400))
        .max(1);
    let at = now
        + chrono::Duration::from_std(jitter_up_to_10_percent(Duration::from_secs(
            base_secs as u64,
        )))
        .unwrap_or_default();
    at.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The worker loop; started by `serve` next to the other workers when
/// `[feeds] enabled` and stopped by the shutdown channel (§5.7.1).
///
/// Spec: §5.15.4, §5.7.1
pub async fn run_with_shutdown(
    federation: FederationConfig<AppState>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        let ms = federation.feed_poll_ms.load(Ordering::Relaxed);
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = tokio::time::sleep(Duration::from_millis(ms)) => {
                let data = federation.to_request_data();
                match process_due_polls(&data).await {
                    Ok(0) => {}
                    Ok(polled) => tracing::debug!(polled, "feed polls processed"),
                    Err(err) => tracing::warn!(%err, "feed poll run failed"),
                }
            }
        }
    }
}

/// One worker pass: repair missing jobs, claim due jobs and poll them with
/// bounded concurrency. Returns the number of claimed jobs.
///
/// Spec: §5.15.4
pub async fn process_due_polls(data: &FedData) -> Result<usize, sqlx::Error> {
    let now = Utc::now();
    let now_s = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    // Crash repair: every active source without a pending job gets one.
    for source in list_active_sources_without_job(&data.db).await? {
        let due = source.next_poll_at.clone().unwrap_or_else(|| now_s.clone());
        enqueue_poll_job(&data.db, &source.id, &due).await?;
    }
    let jobs = list_due_poll_jobs(&data.db, &now_s, BATCH_LIMIT).await?;
    if jobs.is_empty() {
        return Ok(0);
    }
    let global = Arc::new(Semaphore::new(MAX_GLOBAL_FETCHES));
    let hosts: Arc<Mutex<HashMap<String, Arc<Semaphore>>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut handles = Vec::new();
    for job in jobs {
        // The host for the per-host limit; a source that disappeared is
        // skipped (the claim filter re-checks the state anyway).
        let Ok(Some(source)) = feed_import::get_source_by_id(&data.db, &job.source_id).await else {
            continue;
        };
        let host = url::Url::parse(&source.url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_lowercase()))
            .unwrap_or_default();
        let claimed_until = (now + CLAIM_WINDOW)
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let Some(claimed) = claim_poll_job(&data.db, job.id, &now_s, &claimed_until).await? else {
            continue;
        };
        let host_sem = {
            let mut map = hosts.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(
                map.entry(host)
                    .or_insert_with(|| Arc::new(Semaphore::new(MAX_PER_HOST_FETCHES))),
            )
        };
        let global = Arc::clone(&global);
        let data = data.reset_request_count();
        handles.push(tokio::spawn(async move {
            let _global_permit = global.acquire_owned().await;
            let _host_permit = host_sem.acquire_owned().await;
            poll_one(&data, &claimed, &source).await;
        }));
    }
    let mut polled = 0;
    for handle in handles {
        match handle.await {
            Ok(()) => polled += 1,
            Err(err) => tracing::warn!(%err, "feed poll task panicked"),
        }
    }
    Ok(polled)
}

/// Polls one claimed job: conditional fetch, parse, import, record, finish.
/// Never logs a URL, body or feed text – source id and codes only.
///
/// Spec: §5.15.4, §5.15.5
async fn poll_one(data: &FedData, job: &FeedPollJob, source: &FeedSource) {
    let now = Utc::now();
    let now_s = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let claim = job.claimed_until.clone().unwrap_or_default();
    if source.status != "active" {
        // Paused or reconfigured since the claim: consume the job without
        // scheduling (the lifecycle owns re-activation).
        let _ = mark_poll_done(&data.db, job.id, &claim, &now_s).await;
        return;
    }
    let outcome = fetch_feed(
        &data.delivery_client,
        &data.db,
        &data.config,
        &source.url,
        source.etag.as_deref(),
        source.last_modified.as_deref(),
    )
    .await;
    match outcome {
        Ok(FetchOutcome::Fetched {
            body,
            etag,
            last_modified,
        }) => {
            let limits = FeedLimits {
                max_bytes: data.config.feeds.max_response_bytes as usize,
                max_items: data.config.feeds.max_items_per_poll as usize,
                ..FeedLimits::default()
            };
            let feed = match parse_feed(&body, &limits, &source.url) {
                Ok(feed) => feed,
                Err(err) => {
                    fail_permanent(data, job, &claim, source, err.code(), &now_s).await;
                    return;
                }
            };
            // One transaction per item, all with the same `now`; one broken
            // item never stops the others (§5.15.4).
            for item in feed.items.iter() {
                if let Err(err) = import_item(data, source, item, now, ImportMode::Poll).await {
                    match err {
                        ImportError::ConfigChanged
                        | ImportError::SourceGone
                        | ImportError::ClubUnavailable => {
                            // The source or club changed since the fetch:
                            // consume the job without storing validators or
                            // scheduling (the owner re-activates).
                            tracing::warn!(
                                source = %source.id,
                                url_hash = %source.url_hash,
                                "feed source changed since the fetch, poll stopped"
                            );
                            let _ = mark_poll_done(&data.db, job.id, &claim, &now_s).await;
                            return;
                        }
                        other => {
                            tracing::warn!(
                                source = %source.id,
                                url_hash = %source.url_hash,
                                error = %other,
                                "feed item import failed"
                            );
                        }
                    }
                }
            }
            // Validators are stored only after all items are processed.
            let next = next_poll_at(source, feed.interval_hint_minutes(), now);
            if let Err(err) = record_poll_success(
                data,
                &source.id,
                &now_s,
                &next,
                Some((etag.as_deref(), last_modified.as_deref())),
            )
            .await
            {
                tracing::warn!(source = %source.id, %err, "could not record poll success");
            }
            review_digest(data, source.actor_id, &now_s).await;
            finish_job(data, job, &claim, &source.id, &next, &now_s).await;
        }
        Ok(FetchOutcome::NotModified) => {
            let next = next_poll_at(source, None, now);
            if let Err(err) = record_poll_success(data, &source.id, &now_s, &next, None).await {
                tracing::warn!(source = %source.id, %err, "could not record poll success");
            }
            review_digest(data, source.actor_id, &now_s).await;
            finish_job(data, job, &claim, &source.id, &next, &now_s).await;
        }
        Err(err) => {
            if !err.retryable {
                fail_permanent(data, job, &claim, source, err.code, &now_s).await;
                return;
            }
            // Retryable: backoff by attempt, or a longer Retry-After.
            let delay = poll_retry_delay(job.attempts).map(|schedule| match err.retry_after {
                Some(retry_after) => schedule.max(retry_after),
                None => schedule,
            });
            match delay {
                Some(delay) => {
                    let retry_at = (now + chrono::Duration::from_std(delay).unwrap_or_default())
                        .format("%Y-%m-%dT%H:%M:%SZ")
                        .to_string();
                    let ok = mark_poll_retry(&data.db, job.id, &claim, &retry_at, err.code)
                        .await
                        .unwrap_or(false);
                    if ok {
                        // If the claim was lost, change nothing more.
                        let _ = record_poll_failure(
                            data,
                            &source.id,
                            &now_s,
                            err.code,
                            Some(&retry_at),
                            false,
                        )
                        .await;
                    }
                }
                None => fail_permanent(data, job, &claim, source, err.code, &now_s).await,
            }
        }
    }
}

/// Permanent failure: the job fails and the source becomes `error`
/// (§5.15.4). Every failure is recorded; a lost claim changes nothing more.
///
/// Spec: §5.15.4
async fn fail_permanent(
    data: &FedData,
    job: &FeedPollJob,
    claim: &str,
    source: &FeedSource,
    code: &str,
    now_s: &str,
) {
    let ok = mark_poll_failed(&data.db, job.id, claim, now_s, code)
        .await
        .unwrap_or(false);
    if ok {
        let _ = record_poll_failure(data, &source.id, now_s, code, None, true).await;
        tracing::warn!(
            source = %source.id,
            url_hash = %source.url_hash,
            error = code,
            "feed poll failed permanently, source set to error"
        );
    }
}

/// Checks the M-15 review digest after a successful poll: one mail per
/// club per 7 days while pending items exist, never for suspended clubs
/// (§5.11.7). Errors are logged without URLs or addresses.
///
/// Spec: §5.11.7 (M-15)
async fn review_digest(data: &FedData, actor_id: i64, now_s: &str) {
    if let Err(err) = feed_import::queue_review_digest(data, actor_id, now_s).await {
        tracing::warn!(%err, "could not queue the feed review digest");
    }
}

/// Finishes a successful poll: `mark_poll_done` and `enqueue_poll_job` in
/// one transaction. A lost claim rolls back – nothing more is changed.
///
/// Spec: §5.15.4
async fn finish_job(
    data: &FedData,
    job: &FeedPollJob,
    claim: &str,
    source_id: &str,
    next: &str,
    now_s: &str,
) {
    let Ok(mut tx) = crate::db::begin_write(&data.db).await else {
        return;
    };
    let Ok(done) = mark_poll_done(&mut *tx, job.id, claim, now_s).await else {
        let _ = tx.rollback().await;
        return;
    };
    if !done {
        let _ = tx.rollback().await;
        return; // claim lost: change nothing more
    }
    if enqueue_poll_job(&mut *tx, source_id, next).await.is_err() {
        let _ = tx.rollback().await;
        return;
    }
    let _ = tx.commit().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec: §5.15.4 – the backoff schedule is 1 min, 5 min, 15 min, 1 h,
    /// 6 h, 24 h by attempt, then the job fails.
    #[test]
    fn retry_schedule_matches_spec() {
        assert_eq!(poll_retry_delay(1), Some(Duration::from_secs(60)));
        assert_eq!(poll_retry_delay(2), Some(Duration::from_secs(300)));
        assert_eq!(poll_retry_delay(3), Some(Duration::from_secs(900)));
        assert_eq!(poll_retry_delay(4), Some(Duration::from_secs(3600)));
        assert_eq!(poll_retry_delay(5), Some(Duration::from_secs(21600)));
        assert_eq!(poll_retry_delay(6), Some(Duration::from_secs(86400)));
        assert_eq!(poll_retry_delay(7), None, "after the last step: failed");
        assert_eq!(poll_retry_delay(0), Some(Duration::from_secs(60)));
    }

    /// Spec: §5.15.4 – the jitter stays within +10 %.
    #[test]
    fn jitter_stays_within_10_percent() {
        let base = Duration::from_secs(900);
        for _ in 0..100 {
            let j = jitter_up_to_10_percent(base);
            assert!(j >= base, "{j:?}");
            assert!(j <= base.mul_f64(1.1), "{j:?}");
        }
    }
}

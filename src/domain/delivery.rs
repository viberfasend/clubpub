//! Delivery queue domain functions: the federation layer calls these
//! instead of querying `delivery_job` directly (issue #32, ADR 0009).
//!
//! Spec: §5.6 Delivery, §5.5.4

use crate::domain::error::{DomainError, DomainResult};
use crate::federation::FedData;
/// Whether a `delivery_job` with this `activity_id` for the actor and inbox
/// already exists (idempotency of the Accept, §5.5.4 step 7: a crash between
/// enqueue and "done" must not send a second Accept).
///
/// Spec: §5.5.4, §5.6 Delivery
pub async fn delivery_job_exists(
    data: &FedData,
    actor_id: i64,
    inbox_url: &str,
    activity_id: &str,
) -> DomainResult<bool> {
    let count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM delivery_job WHERE actor_id = ? AND inbox_url = ? AND activity_id = ?",
    )
    .bind(actor_id)
    .bind(inbox_url)
    .bind(activity_id)
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)?;
    Ok(count > 0)
}

/// Number of still-`pending` `delivery_job` rows of this activity
/// (§5.6: the private key is kept until all jobs of the activity are
/// finished).
///
/// Spec: §5.6 Delivery
pub async fn pending_jobs_for_activity(data: &FedData, activity_id: &str) -> DomainResult<i64> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM delivery_job WHERE activity_id = ? AND status = 'pending'",
    )
    .bind(activity_id)
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)
}

/// Removes `private_key_pem` of a `deleted` actor (§5.6: "The key pair is
/// kept until all jobs of this activity are finished, then the private key
/// is removed"; §5.11.5).
///
/// Spec: §5.6 Delivery, §5.11.5 Moderation
pub async fn clear_private_key_if_deleted(data: &FedData, actor_id: i64) -> DomainResult<bool> {
    let updated = sqlx::query("UPDATE actor SET private_key_pem = NULL WHERE id = ? AND status = 'deleted' AND private_key_pem IS NOT NULL")
        .bind(actor_id)
        .execute(&data.db)
        .await
        .map_err(DomainError::internal)?;
    Ok(updated.rows_affected() > 0)
}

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

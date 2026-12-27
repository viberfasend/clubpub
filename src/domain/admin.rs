//! Read views of the admin API (stats, club lists, hosts, pending mails):
//! the API handlers call these instead of querying directly (issue #32,
//! ADR 0009).
//!
//! Spec: §5.3, §5.10.3, §5.10.5

use crate::db::hosts::HostHealth;
use crate::db::models::{Account, Actor, PendingMail};
use crate::domain::error::{DomainError, DomainResult};
use crate::federation::FedData;

/// `(pending_clubs, failing_hosts)` for `GET /admin/stats` (§5.10.5).
///
/// Spec: §5.10.3, §5.10.5
pub async fn stats_counts(data: &FedData) -> DomainResult<(i64, i64)> {
    let pending_clubs = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM actor WHERE kind = 'group' AND status = 'pending'",
    )
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)?;
    let failing_hosts = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM host_health WHERE consecutive_failures > 0",
    )
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)?;
    Ok((pending_clubs, failing_hosts))
}

/// `(total, rows)` of the club list: `kind = 'group'`, optionally filtered
/// by `status`, newest first (`created_at` desc, `id` desc, §5.10.3).
///
/// Spec: §5.10.3
pub async fn list_clubs(
    data: &FedData,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> DomainResult<(i64, Vec<Actor>)> {
    let (total, rows) = match status {
        Some(status) => {
            let total = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM actor WHERE kind = 'group' AND status = ?",
            )
            .bind(status)
            .fetch_one(&data.db)
            .await
            .map_err(DomainError::internal)?;
            let rows = sqlx::query_as::<_, Actor>(
                "SELECT * FROM actor WHERE kind = 'group' AND status = ?
                 ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
            )
            .bind(status)
            .bind(limit)
            .bind(offset)
            .fetch_all(&data.db)
            .await
            .map_err(DomainError::internal)?;
            (total, rows)
        }
        None => {
            let total =
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM actor WHERE kind = 'group'")
                    .fetch_one(&data.db)
                    .await
                    .map_err(DomainError::internal)?;
            let rows = sqlx::query_as::<_, Actor>(
                "SELECT * FROM actor WHERE kind = 'group'
                 ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
            )
            .bind(limit)
            .bind(offset)
            .fetch_all(&data.db)
            .await
            .map_err(DomainError::internal)?;
            (total, rows)
        }
    };
    Ok((total, rows))
}

/// A club (kind `group`) by `actor.id` regardless of status (§5.10.3: the
/// admin sees every status).
///
/// Spec: §5.10.3
pub async fn club_by_id(data: &FedData, id: i64) -> DomainResult<Option<Actor>> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE id = ? AND kind = 'group'")
        .bind(id)
        .fetch_optional(&data.db)
        .await
        .map_err(DomainError::internal)
}

/// The account of a club (`account.actor_id`), if one exists (deleted
/// clubs have none, §5.10.5).
///
/// Spec: §5.10.5, §5.3 `account`
pub async fn account_by_actor_id(data: &FedData, actor_id: i64) -> DomainResult<Option<Account>> {
    sqlx::query_as::<_, Account>("SELECT * FROM account WHERE actor_id = ?")
        .bind(actor_id)
        .fetch_optional(&data.db)
        .await
        .map_err(DomainError::internal)
}

/// All `host_health` entries by `domain` ascending, each with its
/// `pending_jobs` count (§5.10.5 `HostHealth`).
///
/// Spec: §5.10.3, §5.10.5
pub async fn list_hosts(data: &FedData) -> DomainResult<Vec<(HostHealth, i64)>> {
    let rows: Vec<HostHealth> = sqlx::query_as("SELECT * FROM host_health ORDER BY domain")
        .fetch_all(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let mut out = Vec::with_capacity(rows.len());
    for host in rows {
        let pending_jobs = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM delivery_job WHERE host = ? AND status = 'pending'",
        )
        .bind(&host.domain)
        .fetch_one(&data.db)
        .await
        .map_err(DomainError::internal)?;
        out.push((host, pending_jobs));
    }
    Ok(out)
}

/// Number of `pending_mail` rows (§5.10.3 `GET /admin/mail`).
///
/// Spec: §5.10.3, §5.3 `pending_mail`
pub async fn count_pending_mails(data: &FedData) -> DomainResult<i64> {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM pending_mail")
        .fetch_one(&data.db)
        .await
        .map_err(DomainError::internal)
}

/// One page of `pending_mail`, newest first (`created_at` desc, `id` desc,
/// §5.10.3).
///
/// Spec: §5.10.3, §5.3 `pending_mail`
pub async fn list_pending_mails(
    data: &FedData,
    limit: i64,
    offset: i64,
) -> DomainResult<Vec<PendingMail>> {
    sqlx::query_as("SELECT * FROM pending_mail ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?")
        .bind(limit)
        .bind(offset)
        .fetch_all(&data.db)
        .await
        .map_err(DomainError::internal)
}

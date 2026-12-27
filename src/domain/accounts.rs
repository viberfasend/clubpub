//! Account operations of the auth API (register, verify email, change
//! email): the API handlers call these instead of querying directly
//! (issue #32, ADR 0009). Functions ending in `_tx` run inside the caller's
//! write transaction (ADR 0019).
//!
//! Spec: §5.3 `account`, §5.10.2, §5.11.1, §5.11.2

use crate::domain::error::{DomainError, DomainResult};

/// Sets `email_verified_at` if not set yet (§5.11.1 step 2: a registration
/// counts as verified) within the caller's transaction.
///
/// Spec: §5.11.1, §5.3 `account`
pub async fn mark_email_verified_tx(
    conn: &mut sqlx::SqliteConnection,
    account_id: i64,
    now: &str,
) -> DomainResult<()> {
    sqlx::query(
        "UPDATE account SET email_verified_at = COALESCE(email_verified_at, ?) WHERE id = ?",
    )
    .bind(now)
    .bind(account_id)
    .execute(conn)
    .await
    .map_err(DomainError::internal)?;
    Ok(())
}

/// Sets the new email after verification (§5.11.2) within the caller's
/// transaction.
///
/// Spec: §5.11.2, §5.3 `account`
pub async fn set_email_tx(
    conn: &mut sqlx::SqliteConnection,
    account_id: i64,
    email: &str,
) -> DomainResult<()> {
    sqlx::query("UPDATE account SET email = ? WHERE id = ?")
        .bind(email)
        .bind(account_id)
        .execute(conn)
        .await
        .map_err(DomainError::internal)?;
    Ok(())
}

/// Whether an account with this email exists (§5.11.1 step 2: an already
/// registered email gets M-12, nothing is stored).
///
/// Spec: §5.11.1, §5.3 `account`
pub async fn email_taken_tx(conn: &mut sqlx::SqliteConnection, email: &str) -> DomainResult<bool> {
    let found: Option<i64> = sqlx::query_scalar("SELECT id FROM account WHERE email = ?")
        .bind(email)
        .fetch_optional(conn)
        .await
        .map_err(DomainError::internal)?;
    Ok(found.is_some())
}

/// Number of verified pending clubs (§5.11.1 step 2: at most 50).
///
/// Spec: §5.11.1
pub async fn count_pending_verified_tx(conn: &mut sqlx::SqliteConnection) -> DomainResult<i64> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM actor
         JOIN account ON account.actor_id = actor.id
         WHERE actor.kind = 'group' AND actor.status = 'pending'
           AND account.email_verified_at IS NOT NULL",
    )
    .fetch_one(conn)
    .await
    .map_err(DomainError::internal)
}

/// Inserts the account of a new registration within the caller's
/// transaction, with the declaration data (§5.11.1 step 1).
///
/// Spec: §5.11.1, §5.3 `account`
#[allow(clippy::too_many_arguments)]
pub async fn register_account_tx(
    conn: &mut sqlx::SqliteConnection,
    actor_id: i64,
    email: &str,
    pw_hash: &str,
    declaration: &str,
    declaration_version: &str,
    terms_version: &str,
    now: &str,
) -> DomainResult<i64> {
    sqlx::query_scalar::<_, i64>(
        "INSERT INTO account
            (actor_id, email, pw_hash, is_admin, declaration, declaration_version, terms_version, declared_at)
         VALUES (?, ?, ?, 0, ?, ?, ?, ?) RETURNING id",
    )
    .bind(actor_id)
    .bind(email)
    .bind(pw_hash)
    .bind(declaration)
    .bind(declaration_version)
    .bind(terms_version)
    .bind(now)
    .fetch_one(conn)
    .await
    .map_err(DomainError::internal)
}

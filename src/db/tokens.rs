//! Tokens (§5.11.2): a 256-bit random value of which only the SHA-256 is
//! stored; single use. `reset_password` is valid 1 h, `verify_email` and
//! `change_email` 24 h (§5.11.2). Reset, email change and email verification
//! links are built from the raw value via `[web]` (§5.7.2).
//!
//! Spec: §5.3 `token`, §5.11.2, §5.10.5

use crate::db::accounts::hex_sha256;
use sqlx::SqlitePool;
use std::time::Duration;

/// Validity of a password reset token: 1 h (§5.11.2).
///
/// Spec: §5.11.2
pub const RESET_VALIDITY: Duration = Duration::from_secs(3600);

/// Validity of an email verification or email change token: 24 h (§5.11.2).
///
/// Spec: §5.11.2
pub const VERIFY_VALIDITY: Duration = Duration::from_secs(24 * 3600);

/// Token purpose `verify_email` (registration, §5.11.1; the endpoint also
/// accepts it, §5.10.3).
///
/// Spec: §5.3 `token`
pub const VERIFY_EMAIL: &str = "verify_email";

/// Token purpose `change_email` (email change, §5.10.5).
///
/// Spec: §5.3 `token`
pub const CHANGE_EMAIL: &str = "change_email";

/// Token purpose `reset_password` (password reset, §5.10.5).
///
/// Spec: §5.3 `token`
pub const RESET_PASSWORD: &str = "reset_password";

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

/// Creates a token: a fresh 256-bit random value, only its SHA-256 stored
/// (§5.11.2). Returns the raw value for the link and the stored hash.
///
/// Spec: §5.3 `token`, §5.11.2
pub async fn create_token(
    pool: &SqlitePool,
    account_id: i64,
    purpose: &str,
    new_email: Option<&str>,
    validity: Duration,
) -> Result<(String, String), sqlx::Error> {
    let mut bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
    let value = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let hash = hex_sha256(value.as_bytes());
    sqlx::query(
        "INSERT INTO token (hash, account_id, purpose, new_email, expires_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&hash)
    .bind(account_id)
    .bind(purpose)
    .bind(new_email.map(|e| e.to_lowercase()))
    .bind(in_str(validity))
    .execute(pool)
    .await?;
    Ok((value, hash))
}

/// Outcome of consuming a token (single use, §5.11.2): the claimed token,
/// or why it was refused.
///
/// Spec: §5.11.2, §5.10.6
#[derive(Debug)]
pub enum ConsumedToken {
    /// Claimed: the token was unused and unexpired, and is now used.
    Used {
        account_id: i64,
        purpose: String,
        new_email: Option<String>,
    },
    /// Known but past its expiry → `422 token_expired` (§5.10.6).
    Expired,
    /// Unknown or already used → `422 invalid_token` (§5.10.6).
    Invalid,
}

/// Consumes a token atomically (single use, §5.11.2): `used_at` is set only
/// if it was still `NULL`, so two concurrent requests cannot both succeed.
///
/// Spec: §5.3 `token`, §5.11.2
pub async fn consume_token(pool: &SqlitePool, value: &str) -> Result<ConsumedToken, sqlx::Error> {
    let hash = hex_sha256(value.as_bytes());
    // Atomic claim (single use): only a still-unused token can be marked.
    let claimed = sqlx::query("UPDATE token SET used_at = ? WHERE hash = ? AND used_at IS NULL")
        .bind(now_str())
        .bind(&hash)
        .execute(pool)
        .await?
        .rows_affected()
        == 1;
    let Some(row) = sqlx::query_as::<_, (i64, String, Option<String>, String)>(
        "SELECT account_id, purpose, new_email, expires_at FROM token WHERE hash = ?",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(ConsumedToken::Invalid);
    };
    let (account_id, purpose, new_email, expires_at) = row;
    let expired = chrono::DateTime::parse_from_rfc3339(&expires_at)
        .map(|e| e.with_timezone(&chrono::Utc) <= chrono::Utc::now())
        .unwrap_or(true);
    if expired {
        return Ok(ConsumedToken::Expired);
    }
    if !claimed {
        // Someone else consumed it first (single use, §5.11.2).
        return Ok(ConsumedToken::Invalid);
    }
    Ok(ConsumedToken::Used {
        account_id,
        purpose,
        new_email,
    })
}

/// Deletes expired tokens (retention: "until expiry", §5.13.2).
///
/// Spec: §5.13.2
pub async fn purge_expired(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM token WHERE expires_at < ?")
        .bind(now_str())
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pool with the temp dir kept alive (the database file lives in it).
    async fn pool() -> (sqlx::SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("t.sqlite"))
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        // A token needs an account (§5.3: account_id NOT NULL).
        sqlx::query("INSERT INTO account (email, pw_hash) VALUES ('a@b.c', 'x')")
            .execute(&pool)
            .await
            .unwrap();
        (pool, dir)
    }

    /// Spec: §5.11.2 – a token is single use and expires; only its
    /// SHA-256 is stored.
    #[tokio::test]
    async fn tokens_are_single_use_and_expire() {
        let (pool, _dir) = pool().await;
        let account_id: i64 = sqlx::query_scalar("SELECT id FROM account")
            .fetch_one(&pool)
            .await
            .unwrap();
        let (value, hash) = create_token(&pool, account_id, RESET_PASSWORD, None, RESET_VALIDITY)
            .await
            .unwrap();
        assert_eq!(hash.len(), 64, "stored hash");
        assert_ne!(value, hash, "the raw value is not stored");

        // Unknown value → Invalid.
        assert!(matches!(
            consume_token(&pool, "nope").await.unwrap(),
            ConsumedToken::Invalid
        ));
        // Valid token → Used, and single use afterwards.
        match consume_token(&pool, &value).await.unwrap() {
            ConsumedToken::Used {
                account_id: id,
                purpose,
                new_email,
            } => {
                assert_eq!(id, account_id);
                assert_eq!(purpose, RESET_PASSWORD);
                assert_eq!(new_email, None);
            }
            other => panic!("expected Used, got {other:?}"),
        }
        assert!(matches!(
            consume_token(&pool, &value).await.unwrap(),
            ConsumedToken::Invalid
        ));
    }

    /// Spec: §5.11.2 – an expired token answers `token_expired` and is
    /// purged by the retention job (§5.13.2).
    #[tokio::test]
    async fn expired_tokens_answer_expired_and_are_purged() {
        let (pool, _dir) = pool().await;
        let account_id: i64 = sqlx::query_scalar("SELECT id FROM account")
            .fetch_one(&pool)
            .await
            .unwrap();
        // Already expired (validity zero → expires_at = now, forced a
        // second into the past so the strict `< now` of the purge applies).
        let (value, hash) = create_token(&pool, account_id, RESET_PASSWORD, None, Duration::ZERO)
            .await
            .unwrap();
        sqlx::query("UPDATE token SET expires_at = '2000-01-01T00:00:00Z' WHERE hash = ?")
            .bind(&hash)
            .execute(&pool)
            .await
            .unwrap();
        assert!(matches!(
            consume_token(&pool, &value).await.unwrap(),
            ConsumedToken::Expired
        ));
        // Change-email tokens carry the new address (§5.3).
        let (value2, _) = create_token(
            &pool,
            account_id,
            CHANGE_EMAIL,
            Some("New@Example.DE"),
            VERIFY_VALIDITY,
        )
        .await
        .unwrap();
        match consume_token(&pool, &value2).await.unwrap() {
            ConsumedToken::Used { new_email, .. } => {
                assert_eq!(new_email.as_deref(), Some("new@example.de"), "lowercased");
            }
            other => panic!("expected Used, got {other:?}"),
        }
        purge_expired(&pool).await.unwrap();
        let (left,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM token")
            .fetch_one(&pool)
            .await
            .unwrap();
        // The expired token is purged; the valid change-email token
        // (24 h, §5.11.2) stays until its expiry (§5.13.2).
        assert_eq!(left, 1, "only the expired token is purged");
    }
}

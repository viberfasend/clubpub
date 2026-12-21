//! Queries for the `domain_block` table (blocked domains).
//!
//! Spec: §5.3 `domain_block`, §5.11.5 (suspension/blocking), §5.12 (SSRF)

use sqlx::{SqliteExecutor, SqlitePool};

/// One `domain_block` row (§5.10.5 `DomainBlock` view; `created_by` stores
/// the account id as text, or `'cli'` for CLI blocks).
///
/// Spec: §5.3 `domain_block`, §5.10.5
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DomainBlockRow {
    pub domain: String,
    pub reason: Option<String>,
    pub public_note: Option<String>,
    pub created_at: String,
    pub created_by: Option<String>,
}

/// Finds the block row of exactly this domain (no subdomain match).
///
/// Spec: §5.3 `domain_block`, §5.10.5
pub async fn find_domain_block(
    pool: &SqlitePool,
    domain: &str,
) -> Result<Option<DomainBlockRow>, sqlx::Error> {
    sqlx::query_as::<_, DomainBlockRow>("SELECT * FROM domain_block WHERE domain = ?")
        .bind(domain.to_lowercase())
        .fetch_optional(pool)
        .await
}

/// Lists all blocked domains, sorted by domain (§5.10.5: the admin list).
///
/// Spec: §5.10.5, §5.11.5
pub async fn list(pool: &SqlitePool) -> Result<Vec<DomainBlockRow>, sqlx::Error> {
    sqlx::query_as::<_, DomainBlockRow>("SELECT * FROM domain_block ORDER BY domain")
        .fetch_all(pool)
        .await
}

/// Checks whether `host` is blocked: an exact row in `domain_block` or a
/// subdomain of a blocked domain (`blocked.example` blocks
/// `a.b.blocked.example`).
///
/// Spec: §5.5.4 step 1 (domain block), §5.11.5, §5.12
pub async fn domain_blocked(
    executor: impl SqliteExecutor<'_>,
    host: &str,
) -> Result<bool, sqlx::Error> {
    let host = host.to_lowercase();
    // Domain names cannot contain `%` or `_` (§5.7.2 domain charset), so
    // the LIKE pattern is safe.
    let blocked = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM domain_block WHERE domain = ? OR ? LIKE '%.' || domain",
    )
    .bind(&host)
    .bind(&host)
    .fetch_one(executor)
    .await?;
    Ok(blocked > 0)
}

/// Inserts a domain block (exact domain, lowercased).
///
/// Spec: §5.3 `domain_block`, §5.11.5
pub async fn insert_domain_block(
    pool: &SqlitePool,
    domain: &str,
    reason: Option<&str>,
    public_note: Option<&str>,
    created_by: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT OR IGNORE INTO domain_block (domain, reason, public_note, created_by)
         VALUES (?, ?, ?, ?)",
    )
    .bind(domain.to_lowercase())
    .bind(reason)
    .bind(public_note)
    .bind(created_by)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn domain_blocked_matches_exact_host_and_subdomains() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("test.sqlite"))
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();

        assert!(!domain_blocked(&pool, "mastodon.example").await.unwrap());
        insert_domain_block(&pool, "Blocked.example", Some("spam"), None, None)
            .await
            .unwrap();
        assert!(domain_blocked(&pool, "blocked.example").await.unwrap());
        assert!(domain_blocked(&pool, "a.b.blocked.example").await.unwrap());
        assert!(!domain_blocked(&pool, "notblocked.example").await.unwrap());
        assert!(!domain_blocked(&pool, "evilblocked.example").await.unwrap());
    }
}

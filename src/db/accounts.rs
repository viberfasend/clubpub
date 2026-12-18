//! Accounts and sessions (pilot §4.1: accounts are created by the CLI;
//! registration is MVP). Password hashing is Argon2id in
//! `spawn_blocking` (§5.11.2); only the SHA-256 of the session cookie value
//! is stored (ADR 0011).
//!
//! Spec: §5.3 `account`/`session`, §5.11.2, ADR 0011

use crate::db::models::{Account, Session};
use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Algorithm, Argon2, Params, Version,
};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::time::Duration;

/// Argon2id parameters (§5.11.2): m = 47104 KiB, t = 1, p = 1 (OWASP).
///
/// Spec: §5.11.2
pub const ARGON2_M_KIB: u32 = 47104;

/// Argon2id time cost (§5.11.2).
///
/// Spec: §5.11.2
pub const ARGON2_T_COST: u32 = 1;

/// Argon2id parallelism (§5.11.2).
///
/// Spec: §5.11.2
pub const ARGON2_P_COST: u32 = 1;

/// Most Argon2 computations (hash or verify) running at once. Each one
/// needs 46 MiB and a full core (§5.11.2); without a cap a flood of logins
/// or registrations from many addresses – which per-IP limits do not stop –
/// exhausts memory and starves every other request. Further callers wait
/// for a permit.
///
/// Spec: §5.11.2, §5.12
fn argon2_permits() -> &'static tokio::sync::Semaphore {
    static PERMITS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    PERMITS.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        tokio::sync::Semaphore::new(cores.clamp(1, 4))
    })
}

/// Argon2 instance with the §5.11.2 parameters.
fn argon2() -> Result<Argon2<'static>, argon2::Error> {
    let params = Params::new(ARGON2_M_KIB, ARGON2_T_COST, ARGON2_P_COST, None)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Minimum password length (characters, §5.11.2).
///
/// Spec: §5.11.2
pub const MIN_PASSWORD_LEN: usize = 15;

/// Maximum password length (characters, §5.11.2).
///
/// Spec: §5.11.2
pub const MAX_PASSWORD_LEN: usize = 128;

/// Idle timeout of a normal session: 8 h (§5.11.2).
///
/// Spec: §5.11.2
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(8 * 3600);

/// Absolute timeout of a normal session: 30 days (§5.11.2).
///
/// Spec: §5.11.2
pub const ABSOLUTE_TIMEOUT: Duration = Duration::from_secs(30 * 24 * 3600);

/// Idle timeout of an admin session: 2 h (§5.11.2).
///
/// Spec: §5.11.2
pub const ADMIN_IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 3600);

/// Absolute timeout of an admin session: 12 h (§5.11.2).
///
/// Spec: §5.11.2
pub const ADMIN_ABSOLUTE_TIMEOUT: Duration = Duration::from_secs(12 * 3600);

/// Small embedded blocklist of common passwords (§5.11.2); the club name,
/// slug and email are added per account.
///
/// Spec: §5.11.2
const PASSWORD_BLOCKLIST: [&str; 16] = [
    "password",
    "password1",
    "123456789012",
    "12345678901234",
    "qwertyuiopasdf",
    "letmeinletmein",
    "iloveyou12345",
    "adminadmin12",
    "welcome12345",
    "sommerfest2027",
    "vereinsheim12",
    "fussballfussb",
    "passwortpass",
    "geheimgeheim1",
    "change-me-1234",
    "clubpubclubpub",
];

/// Common passwords of at least 15 characters (§5.11.2 blocklist): the
/// entries of the SecLists `Pwdb_top-1000000` list (MIT, see
/// `common-passwords.LICENSE`) that are 15–128 printable ASCII characters,
/// lowercased, sorted and deduplicated (about 5 000). Shorter entries are
/// already refused by the minimum length.
///
/// Spec: §5.11.2
const COMMON_PASSWORDS: &str = include_str!("common-passwords.txt");

/// Whether a lowercased password is on the common-password list, as it is
/// or with trailing digits and symbols removed (`…2024!`).
///
/// Spec: §5.11.2
fn is_common_password(lower: &str) -> bool {
    static LIST: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let list = LIST.get_or_init(|| COMMON_PASSWORDS.lines().collect());
    let stem = lower.trim_end_matches(|c: char| !c.is_alphabetic());
    list.binary_search(&lower).is_ok() || (stem != lower && list.binary_search(&stem).is_ok())
}

/// Validates a password: 15–128 characters, not on the blocklist, not
/// containing the club name, slug or email (§5.11.2). Returns the §5.10.6
/// field code.
///
/// Spec: §5.11.2, §5.10.6
pub fn validate_password(
    password: &str,
    club_name: Option<&str>,
    slug: Option<&str>,
    email: Option<&str>,
) -> Result<(), &'static str> {
    let len = password.chars().count();
    if len < MIN_PASSWORD_LEN {
        return Err("password_too_short");
    }
    if len > MAX_PASSWORD_LEN {
        return Err("password_too_long");
    }
    let lower = password.to_lowercase();
    if PASSWORD_BLOCKLIST.iter().any(|b| lower.contains(b)) || is_common_password(&lower) {
        return Err("password_blocked");
    }
    for personal in [club_name, slug, email].into_iter().flatten() {
        let p = personal.to_lowercase();
        if p.len() >= 4 && lower.contains(&p) {
            return Err("password_blocked");
        }
    }
    Ok(())
}

/// Hashes a password with Argon2id (m = 47104 KiB, t = 1, p = 1) in
/// `spawn_blocking` (§5.11.2); returns the PHC string. The salt is generated
/// by the `getrandom`-backed default of `PasswordHasher::hash_password`.
///
/// Spec: §5.11.2
pub async fn hash_password(password: &str) -> crate::Result<String> {
    let password = password.to_owned();
    let _permit = argon2_permits()
        .acquire()
        .await
        .map_err(|err| crate::Error::Internal(err.into()))?;
    let joined = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let argon2 = argon2()?;
        Ok(argon2.hash_password(password.as_bytes())?.to_string())
    })
    .await;
    match joined {
        Ok(inner) => inner.map_err(crate::Error::Internal),
        Err(err) => Err(crate::Error::Internal(err.into())),
    }
}

/// Verifies a password against a PHC hash in `spawn_blocking`; the Argon2
/// parameters are taken from the hash itself, so old hashes keep working
/// and [`needs_rehash`] decides whether login re-hashes (§5.11.2).
///
/// Spec: §5.11.2
pub async fn verify_password(password: &str, phc: &str) -> bool {
    let password = password.to_owned();
    let phc = phc.to_owned();
    let Ok(_permit) = argon2_permits().acquire().await else {
        return false;
    };
    tokio::task::spawn_blocking(move || {
        let parsed = match PasswordHash::new(&phc) {
            Ok(parsed) => parsed,
            Err(_) => return false,
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
    .await
    .unwrap_or(false)
}

/// Whether a stored PHC hash was made with other parameters than the
/// current ones (algorithm, version, m, t, p of §5.11.2) – then it is
/// re-hashed after the next successful login. Unparsable hashes count as
/// outdated.
///
/// Spec: §5.11.2
pub fn needs_rehash(phc: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return true;
    };
    if parsed.algorithm != Algorithm::Argon2id.ident() {
        return true;
    }
    if parsed.version != Some(Version::V0x13.into()) {
        return true;
    }
    match Params::try_from(&parsed) {
        Ok(params) => {
            params.m_cost() != ARGON2_M_KIB
                || params.t_cost() != ARGON2_T_COST
                || params.p_cost() != ARGON2_P_COST
        }
        Err(_) => true,
    }
}

/// Replaces an outdated password hash after a successful login (§5.11.2:
/// re-hashed on login when parameters change). Sessions stay – the password
/// itself did not change. Only replaces `old_hash`, so a password change
/// that happened in between is never overwritten.
///
/// Spec: §5.11.2
pub async fn upgrade_hash(
    pool: &SqlitePool,
    account_id: i64,
    old_hash: &str,
    new_hash: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE account SET pw_hash = ? WHERE id = ? AND pw_hash = ?")
        .bind(new_hash)
        .bind(account_id)
        .bind(old_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// A fixed dummy PHC hash (of a random constant) verified against for unknown
/// emails, so the response time does not reveal whether the email exists
/// (§5.11.2). Computed once per process.
///
/// Spec: §5.11.2
pub fn dummy_hash() -> &'static str {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static FALLBACK: &str = "$argon2id$v=19$m=47104,t=1,p=1$c29tZXNhbHQ$invalid";
    DUMMY.get_or_init(|| {
        let result: anyhow::Result<String> = (|| {
            let a = argon2()?;
            Ok(a.hash_password(b"clubpub-dummy-password")?.to_string())
        })();
        result.unwrap_or_else(|_| FALLBACK.to_owned())
    })
}

/// Creates an account row.
///
/// Spec: §5.3 `account`, §5.7.1 (CLI)
pub async fn create_account(
    pool: &SqlitePool,
    actor_id: Option<i64>,
    email: &str,
    pw_hash: &str,
    is_admin: bool,
    email_verified_at: Option<&str>,
) -> Result<Account, sqlx::Error> {
    sqlx::query_as::<_, Account>(
        "INSERT INTO account (actor_id, email, pw_hash, is_admin, email_verified_at)
         VALUES (?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(actor_id)
    .bind(email.to_lowercase())
    .bind(pw_hash)
    .bind(is_admin)
    .bind(email_verified_at)
    .fetch_one(pool)
    .await
}

/// Finds an account by email (lowercased).
///
/// Spec: §5.3 `account`, §5.11.2
pub async fn find_account_by_email(
    pool: &SqlitePool,
    email: &str,
) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as::<_, Account>("SELECT * FROM account WHERE email = ?")
        .bind(email.to_lowercase())
        .fetch_optional(pool)
        .await
}

/// Finds an account by id.
///
/// Spec: §5.3 `account`
pub async fn find_account_by_id(
    pool: &SqlitePool,
    id: i64,
) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as::<_, Account>("SELECT * FROM account WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Updates the password hash and revokes all sessions of the account
/// (`keep_session = None`) or all other ones (§5.11.2) within the caller's
/// transaction – the M-08 mail of §5.11.7 is inserted into the same
/// transaction.
///
/// Spec: §5.11.2, §5.10.3 `PUT /me/password`, §5.11.7
pub async fn set_password_in_tx(
    conn: &mut sqlx::SqliteConnection,
    account_id: i64,
    pw_hash: &str,
    keep_session: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE account SET pw_hash = ? WHERE id = ?")
        .bind(pw_hash)
        .bind(account_id)
        .execute(&mut *conn)
        .await?;
    if let Some(keep) = keep_session {
        sqlx::query("DELETE FROM session WHERE account_id = ? AND id_hash != ?")
            .bind(account_id)
            .bind(keep)
            .execute(&mut *conn)
            .await?;
    } else {
        sqlx::query("DELETE FROM session WHERE account_id = ?")
            .bind(account_id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Updates the password hash and revokes all other sessions of the account
/// (§5.11.2: password change revokes all other sessions).
///
/// Spec: §5.11.2, §5.10.3 `PUT /me/password`
pub async fn set_password(
    pool: &SqlitePool,
    account_id: i64,
    pw_hash: &str,
    keep_session: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut conn = pool.acquire().await?;
    set_password_in_tx(&mut conn, account_id, pw_hash, keep_session).await
}

/// Finds the account of a club by its actor id (§5.11.7 mails to the club
/// address).
///
/// Spec: §5.3 `account`, §5.11.7
pub async fn find_account_by_actor(
    pool: &SqlitePool,
    actor_id: i64,
) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as::<_, Account>("SELECT * FROM account WHERE actor_id = ?")
        .bind(actor_id)
        .fetch_optional(pool)
        .await
}

/// Sets `last_login_at` to now.
///
/// Spec: §5.3 `account`, §5.11.2
pub async fn touch_last_login(pool: &SqlitePool, account_id: i64) -> Result<(), sqlx::Error> {
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    sqlx::query("UPDATE account SET last_login_at = ? WHERE id = ?")
        .bind(now)
        .bind(account_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Creates a session: 256-bit random value, only its SHA-256 stored (ADR
/// 0011). Returns the cookie value and the row.
///
/// Spec: §5.3 `session`, §5.11.2, ADR 0011
pub async fn create_session(
    pool: &SqlitePool,
    account_id: i64,
    is_admin: bool,
) -> Result<(String, Session), sqlx::Error> {
    let mut bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
    let value = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let id_hash = hex_sha256(value.as_bytes());
    let now = chrono::Utc::now();
    let (idle, absolute) = if is_admin {
        (ADMIN_IDLE_TIMEOUT, ADMIN_ABSOLUTE_TIMEOUT)
    } else {
        (IDLE_TIMEOUT, ABSOLUTE_TIMEOUT)
    };
    let _ = idle; // idle is enforced at read time via last_seen_at
    let created = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let expires = (now + chrono::Duration::from_std(absolute).unwrap_or_default())
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let row = sqlx::query_as::<_, Session>(
        "INSERT INTO session (id_hash, account_id, created_at, last_seen_at, expires_at)
         VALUES (?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(&id_hash)
    .bind(account_id)
    .bind(&created)
    .bind(&created)
    .bind(&expires)
    .fetch_one(pool)
    .await?;
    Ok((value, row))
}

/// Finds a session by the cookie value (SHA-256 stored, §5.11.2) and checks
/// the absolute expiry; updates `last_seen_at`. Returns `None` for unknown
/// or expired sessions. The idle timeout is enforced by the caller via
/// `last_seen_at`.
///
/// Spec: §5.3 `session`, §5.11.2
pub async fn find_session(
    pool: &SqlitePool,
    cookie_value: &str,
) -> Result<Option<Session>, sqlx::Error> {
    let id_hash = hex_sha256(cookie_value.as_bytes());
    let session = sqlx::query_as::<_, Session>("SELECT * FROM session WHERE id_hash = ?")
        .bind(&id_hash)
        .fetch_optional(pool)
        .await?;
    let Some(session) = session else {
        return Ok(None);
    };
    let now = chrono::Utc::now();
    let expires = chrono::DateTime::parse_from_rfc3339(&session.expires_at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .ok();
    if expires.is_none_or(|e| e <= now) {
        sqlx::query("DELETE FROM session WHERE id_hash = ?")
            .bind(&id_hash)
            .execute(pool)
            .await?;
        return Ok(None);
    }
    Ok(Some(session))
}

/// Updates `last_seen_at` (idle sliding window, §5.11.2).
///
/// Spec: §5.11.2
pub async fn touch_session(pool: &SqlitePool, id_hash: &str) -> Result<(), sqlx::Error> {
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    sqlx::query("UPDATE session SET last_seen_at = ? WHERE id_hash = ?")
        .bind(now)
        .bind(id_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes one session (logout).
///
/// Spec: §5.3 `session`, §5.11.2
pub async fn delete_session(pool: &SqlitePool, id_hash: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM session WHERE id_hash = ?")
        .bind(id_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes the expired sessions (retention job, §5.13).
///
/// Spec: §5.13, §5.3 `session(expires_at)` index
pub async fn purge_expired_sessions(pool: &SqlitePool, now: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM session WHERE expires_at < ?")
        .bind(now)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// SHA-256 hex of the input.
///
/// Spec: §5.11.2 (only the hash of the cookie value is stored)
pub fn hex_sha256(input: &[u8]) -> String {
    let hash = Sha256::digest(input);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_policy() {
        assert_eq!(
            validate_password("short", None, None, None),
            Err("password_too_short")
        );
        assert_eq!(
            validate_password(&"x".repeat(129), None, None, None),
            Err("password_too_long")
        );
        assert_eq!(
            validate_password("password1234567", None, None, None),
            Err("password_blocked")
        );
        // Common passwords of the embedded list (§5.11.2), in any case and
        // with trailing digits or symbols appended.
        assert_eq!(
            validate_password("Iloveyou123456789", None, None, None),
            Err("password_blocked")
        );
        let entry = COMMON_PASSWORDS
            .lines()
            .find(|l| l.chars().all(|c| c.is_ascii_lowercase()))
            .unwrap();
        assert_eq!(
            validate_password(&format!("{}2027!", entry.to_uppercase()), None, None, None),
            Err("password_blocked")
        );
        // The list is sorted, deduplicated and holds only 15–128 printable
        // ASCII characters, as the binary search and the policy assume.
        let lines: Vec<&str> = COMMON_PASSWORDS.lines().collect();
        assert!(lines.len() > 5_000);
        assert!(lines.windows(2).all(|w| w[0] < w[1]));
        assert!(lines.iter().all(|l| (15..=128).contains(&l.len())
            && l.bytes()
                .all(|b| (0x21..0x7f).contains(&b) && !b.is_ascii_uppercase())));
        // Club name contained → blocked.
        assert_eq!(
            validate_password("TV Musterdorf 2027!", Some("tv musterdorf"), None, None),
            Err("password_blocked")
        );
        assert!(validate_password(
            "s3cure!Enough#2027",
            Some("tv musterdorf"),
            Some("tv-musterdorf"),
            Some("a@b.c")
        )
        .is_ok());
    }

    #[test]
    fn sha256_hex_is_stable() {
        assert_eq!(hex_sha256(b"abc").len(), 64);
        assert_eq!(
            hex_sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn hash_and_verify_roundtrip() {
        let hash = hash_password("s3cure!Enough#2027").await.unwrap();
        assert!(
            hash.starts_with("$argon2id$v=19$m=47104,t=1,p=1$"),
            "{hash}"
        );
        assert!(verify_password("s3cure!Enough#2027", &hash).await);
        assert!(!verify_password("wrong-password", &hash).await);
        assert!(!verify_password("x", "not a hash").await);
        // Current parameters: no rehash; other parameters: rehash (§5.11.2).
        assert!(!needs_rehash(&hash));
        let weak = Argon2::new(
            Algorithm::Argon2id,
            Version::V0x13,
            Params::new(19456, 2, 1, None).unwrap(),
        )
        .hash_password(b"s3cure!Enough#2027")
        .unwrap()
        .to_string();
        assert!(needs_rehash(&weak));
        assert!(verify_password("s3cure!Enough#2027", &weak).await);
        assert!(needs_rehash("not a hash"));
    }
}

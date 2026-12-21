//! Database access: SQLite via sqlx, migrations embedded.
//!
//! Spec: §5.3 Data model, ADR 0005

pub mod accounts;
pub mod actors;
pub mod audit;
pub mod blocks;
pub mod events;
pub mod feed_import;
pub mod feeds;
pub mod hosts;
pub mod inbox_items;
pub mod models;
pub mod notes;
pub mod outbox;
pub mod queue;
pub mod reactions;
pub mod retention;
pub mod startup;
pub mod tokens;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;
use std::path::Path;
use std::time::Duration;

/// Opens (and creates if needed) the SQLite database in WAL mode.
///
/// Spec: §2.2 (SQLite in WAL mode), §5.7 (one SQLite file)
pub async fn connect(path: &Path) -> Result<SqlitePool, sqlx::Error> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await
}

/// Starts a write transaction with `BEGIN IMMEDIATE`: it takes the write
/// lock at once and waits for it within the busy timeout. A deferred
/// `BEGIN` that reads first and writes later fails with `SQLITE_BUSY`
/// (`database is locked`) without waiting in WAL mode when another
/// connection – the inbox, delivery or mail worker – commits in between.
/// Every transaction that writes uses this.
///
/// Spec: §2.2 (SQLite in WAL mode)
pub async fn begin_write(
    pool: &SqlitePool,
) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>, sqlx::Error> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

/// Runs all migrations from `migrations/` (embedded into the binary).
///
/// Spec: §5.3 Data model
pub async fn migrate(pool: &SqlitePool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations").run(pool).await
}

/// Checks that the database responds (for `GET /healthz`).
///
/// Spec: §5.2 URL scheme (`/healthz`)
pub async fn ping(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrations_create_first_schema() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        migrate(&pool).await.unwrap();

        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite%' ORDER BY name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let tables: Vec<_> = tables.into_iter().map(|(n,)| n).collect();
        assert_eq!(
            tables,
            [
                "account",
                "actor",
                "audit_log",
                "delivery_job",
                "domain_block",
                "event",
                "feed_item",
                "feed_poll_job",
                "feed_source",
                "follower",
                "host_health",
                "inbox_item",
                "inbox_queue",
                "instance",
                "mail_job",
                "note",
                "object_reaction",
                "pending_mail",
                "received_activity",
                "remote_actor",
                "session",
                "token"
            ]
        );

        let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(mode, "wal");
    }

    /// Spec: §5.3 revision 2 – migration 2 rebuilds `actor` (new status
    /// values and columns, nullable `private_key_pem`, index
    /// `actor(kind, status, category)`) without losing rows, and adds
    /// `instance.default_timezone`.
    #[tokio::test]
    async fn migration2_actor_revision2_keeps_rows() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        // One single connection throughout, so the table rebuild is visible
        // to every following statement (no pooled-connection snapshot race).
        let mut conn = pool.acquire().await.unwrap();

        // Apply only migration 1, then insert rows into the old schema.
        migrator.run_to(20261212000000, &mut *conn).await.unwrap();
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem)
             VALUES ('group', 'tv-musterdorf', 'https://vereine.example/v/tv-musterdorf', 'TV Musterdorf', 'active', 'PRIVATE', 'PUBLIC')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let (actor_id,): (i64,) =
            sqlx::query_as("SELECT id FROM actor WHERE slug = 'tv-musterdorf'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO follower (local_actor_id, remote_actor_id, follow_activity_id)
             VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/follows/1')",
        )
        .bind(actor_id)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO event (uuid, actor_id, name, start_time) VALUES ('uuid-1', ?, 'Kinderturnen', '2027-01-15T16:00:00Z')",
        )
        .bind(actor_id)
        .execute(&mut *conn)
        .await
        .unwrap();

        // Apply migration 2.
        migrator.run(&mut *conn).await.unwrap();

        // Rows survived the table rebuild; new columns have their defaults.
        let actor = sqlx::query_as::<_, crate::db::models::Actor>(
            "SELECT * FROM actor WHERE slug = 'tv-musterdorf'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(actor.status, "active");
        assert_eq!(actor.private_key_pem.as_deref(), Some("PRIVATE"));
        assert!(actor.discoverable);
        assert_eq!(actor.legal_form, None);
        assert_eq!(actor.status_reason, None);
        let (followers,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM follower")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(followers, 1);
        let (events,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM event")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(events, 1);

        // Status CHECK now allows rejected/deleted; private_key_pem is nullable.
        let (sql,): (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE name = 'actor'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert!(sql.contains("'rejected'"), "{sql}");
        assert!(sql.contains("'deleted'"), "{sql}");
        let (notnull,): (i64,) = sqlx::query_as(
            "SELECT [notnull] FROM pragma_table_info('actor') WHERE name = 'private_key_pem'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(notnull, 0, "private_key_pem must be nullable");

        // Index per §5.3 and instance.default_timezone.
        let (idx,): (String,) = sqlx::query_as(
            "SELECT sql FROM sqlite_master WHERE name = 'actor_kind_status_category_idx'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert!(idx.contains("kind, status, category"), "{idx}");
        let (col, default): (String, Option<String>) = sqlx::query_as(
            "SELECT name, dflt_value FROM pragma_table_info('instance') WHERE name = 'default_timezone'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(col, "default_timezone");
        // §5.14: migration 6 changed the column default to the neutral 'UTC'.
        assert_eq!(default.as_deref(), Some("'UTC'"));

        // Foreign keys still work after the rebuild.
        let fk: Vec<(i64,)> = sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        assert!(fk.is_empty(), "foreign key violations: {fk:?}");
    }

    /// Spec: §5.14 (revision 4, ADR 0017) – migration 6 maps
    /// `legal_form` `ev`→`registered`, `nev`→`unregistered`, updates the
    /// CHECK (table rebuild) and sets the neutral `instance.default_timezone`
    /// column default to 'UTC', without losing rows.
    #[tokio::test]
    async fn migration6_legal_form_region_neutral_keeps_rows() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        let mut conn = pool.acquire().await.unwrap();

        // Apply up to migration 5, then insert actors with the old values.
        migrator.run_to(20261216000000, &mut *conn).await.unwrap();
        for (slug, legal_form) in [
            ("tv-ev", Some("ev")),
            ("tv-nev", Some("nev")),
            ("tv-none", None),
        ] {
            sqlx::query(
                "INSERT INTO actor (kind, slug, ap_id, name, status, legal_form, private_key_pem, public_key_pem)
                 VALUES ('group', ?, ?, ?, 'active', ?, 'PRIVATE', 'PUBLIC')",
            )
            .bind(slug)
            .bind(format!("https://vereine.example/v/{slug}"))
            .bind(slug)
            .bind(legal_form)
            .execute(&mut *conn)
            .await
            .unwrap();
        }
        sqlx::query("INSERT INTO instance (id, domain, name) VALUES (1, 'vereine.example', 'X')")
            .execute(&mut *conn)
            .await
            .unwrap();

        // Apply migration 6.
        migrator.run(&mut *conn).await.unwrap();

        let rows: Vec<(String, Option<String>)> =
            sqlx::query_as("SELECT slug, legal_form FROM actor ORDER BY slug")
                .fetch_all(&mut *conn)
                .await
                .unwrap();
        assert_eq!(
            rows,
            vec![
                ("tv-ev".to_owned(), Some("registered".to_owned())),
                ("tv-nev".to_owned(), Some("unregistered".to_owned())),
                ("tv-none".to_owned(), None),
            ]
        );
        let (sql,): (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE name = 'actor'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert!(sql.contains("'registered'"), "{sql}");
        assert!(!sql.contains("'ev'"), "{sql}");
        // The new CHECK rejects the old values.
        assert!(sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, legal_form, private_key_pem, public_key_pem)
             VALUES ('group', 'x', 'https://x/v/x', 'x', 'active', 'ev', 'P', 'U')"
        )
        .execute(&mut *conn)
        .await
        .is_err());
        // instance row survived; column default is the neutral 'UTC'.
        let (domain,): (String,) = sqlx::query_as("SELECT domain FROM instance WHERE id = 1")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(domain, "vereine.example");
        let (_, default): (String, Option<String>) = sqlx::query_as(
            "SELECT name, dflt_value FROM pragma_table_info('instance') WHERE name = 'default_timezone'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(default.as_deref(), Some("'UTC'"));
        let fk: Vec<(i64,)> = sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        assert!(fk.is_empty(), "foreign key violations: {fk:?}");
    }

    /// Spec: §5.3 revision 3 – migration 3 adds the receive pipeline tables
    /// (`remote_actor`, `received_activity`, `inbox_queue`, `domain_block`),
    /// `follower.inbox`/`shared_inbox` plus the `follower(remote_actor_id)`
    /// index, and `delivery_job.activity_id`/`host`, without losing rows.
    #[tokio::test]
    async fn migration3_receive_pipeline_tables() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        // One single connection throughout (see migration 2 test).
        let mut conn = pool.acquire().await.unwrap();

        // Apply only migrations 1 and 2, then insert rows into the old schema.
        migrator.run_to(20261213000000, &mut *conn).await.unwrap();
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem)
             VALUES ('group', 'tv-musterdorf', 'https://vereine.example/v/tv-musterdorf', 'TV Musterdorf', 'active', 'PRIVATE', 'PUBLIC')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let (actor_id,): (i64,) =
            sqlx::query_as("SELECT id FROM actor WHERE slug = 'tv-musterdorf'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO follower (local_actor_id, remote_actor_id, follow_activity_id)
             VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/follows/1')",
        )
        .bind(actor_id)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO delivery_job (actor_id, inbox_url, payload)
             VALUES (?, 'https://mastodon.example/users/alice/inbox', '{}')",
        )
        .bind(actor_id)
        .execute(&mut *conn)
        .await
        .unwrap();

        // Apply migration 3.
        migrator.run(&mut *conn).await.unwrap();

        // New tables exist.
        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite%' ORDER BY name",
        )
        .fetch_all(&mut *conn)
        .await
        .unwrap();
        let tables: Vec<_> = tables.into_iter().map(|(n,)| n).collect();
        assert_eq!(
            tables,
            [
                "account",
                "actor",
                "audit_log",
                "delivery_job",
                "domain_block",
                "event",
                "feed_item",
                "feed_poll_job",
                "feed_source",
                "follower",
                "host_health",
                "inbox_item",
                "inbox_queue",
                "instance",
                "mail_job",
                "note",
                "object_reaction",
                "pending_mail",
                "received_activity",
                "remote_actor",
                "session",
                "token"
            ]
        );

        // follower gained inbox/shared_inbox; old row kept, columns NULL.
        let cols: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM pragma_table_info('follower') ORDER BY cid")
                .fetch_all(&mut *conn)
                .await
                .unwrap();
        let cols: Vec<_> = cols.into_iter().map(|(c,)| c).collect();
        assert_eq!(
            cols,
            [
                "id",
                "local_actor_id",
                "remote_actor_id",
                "follow_activity_id",
                "created_at",
                "inbox",
                "shared_inbox"
            ]
        );
        let follower = sqlx::query_as::<_, crate::db::models::Follower>(
            "SELECT * FROM follower WHERE remote_actor_id = 'https://mastodon.example/users/alice'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(follower.local_actor_id, actor_id);
        assert_eq!(follower.inbox, None);
        assert_eq!(follower.shared_inbox, None);

        // delivery_job gained activity_id/host; old row kept.
        let job = sqlx::query_as::<_, crate::db::models::DeliveryJob>(
            "SELECT * FROM delivery_job WHERE inbox_url = 'https://mastodon.example/users/alice/inbox'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(job.activity_id, None);
        assert_eq!(job.host, None);

        // Indexes of §5.3.
        let indexes: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND name IN ('follower_remote_actor_idx', 'inbox_queue_due_idx') ORDER BY name",
        )
        .fetch_all(&mut *conn)
        .await
        .unwrap();
        assert_eq!(
            indexes.into_iter().map(|(n,)| n).collect::<Vec<_>>(),
            ["follower_remote_actor_idx", "inbox_queue_due_idx"]
        );

        // inbox_queue: CHECK on status, FK on target_actor_id, NULL = shared.
        sqlx::query(
            "INSERT INTO inbox_queue (activity_json, target_actor_id) VALUES ('{\"type\":\"Follow\"}', ?)",
        )
        .bind(actor_id)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query("INSERT INTO inbox_queue (activity_json) VALUES ('{\"type\":\"Follow\"}')")
            .execute(&mut *conn)
            .await
            .unwrap();
        let bad =
            sqlx::query("INSERT INTO inbox_queue (activity_json, status) VALUES ('{}', 'bogus')")
                .execute(&mut *conn)
                .await;
        assert!(bad.is_err(), "status CHECK must reject 'bogus'");
        let bad_fk = sqlx::query(
            "INSERT INTO inbox_queue (activity_json, target_actor_id) VALUES ('{}', 9999)",
        )
        .execute(&mut *conn)
        .await;
        assert!(
            bad_fk.is_err(),
            "FK on target_actor_id must reject actor 9999"
        );

        // received_activity PK and remote_actor columns.
        sqlx::query(
            "INSERT INTO received_activity (activity_id) VALUES ('https://mastodon.example/follows/1')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let dup = sqlx::query(
            "INSERT INTO received_activity (activity_id) VALUES ('https://mastodon.example/follows/1')",
        )
        .execute(&mut *conn)
        .await;
        assert!(dup.is_err(), "activity_id is the PK");
        sqlx::query(
            "INSERT INTO remote_actor (id, kind, inbox, public_key_pem) VALUES ('https://mastodon.example/users/alice', 'Person', 'https://mastodon.example/users/alice/inbox', 'PEM')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let remote = sqlx::query_as::<_, crate::db::models::RemoteActor>(
            "SELECT * FROM remote_actor WHERE id = 'https://mastodon.example/users/alice'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(remote.kind, "Person");
        assert_eq!(remote.inbox, "https://mastodon.example/users/alice/inbox");
        assert!(remote.fetched_at.ends_with('Z'));
        assert!(remote.last_used_at.ends_with('Z'));

        // Foreign keys still work.
        let fk: Vec<(i64,)> = sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        assert!(fk.is_empty(), "foreign key violations: {fk:?}");
    }
    /// Spec: §5.3 revision 4 – migration 4 rebuilds `event` (new columns
    /// `category`, `previous_start_time`, `federate_after`, `sequence`,
    /// `likes_count`, `announces_count`, the `end_time >= start_time` CHECK and
    /// the §5.3 indexes) without losing rows.
    #[tokio::test]
    async fn migration4_event_revision4_keeps_rows() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        // One single connection throughout (see migration 2 test).
        let mut conn = pool.acquire().await.unwrap();

        migrator.run_to(20261214000000, &mut *conn).await.unwrap();
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem)
             VALUES ('group', 'tv-musterdorf', 'https://vereine.example/v/tv-musterdorf', 'TV Musterdorf', 'active', 'PRIVATE', 'PUBLIC')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let (actor_id,): (i64,) =
            sqlx::query_as("SELECT id FROM actor WHERE slug = 'tv-musterdorf'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO event (uuid, actor_id, name, start_time, end_time) VALUES ('uuid-1', ?, 'Kinderturnen', '2027-01-15T16:00:00Z', '2027-01-15T17:00:00Z')",
        )
        .bind(actor_id)
        .execute(&mut *conn)
        .await
        .unwrap();

        migrator.run(&mut *conn).await.unwrap();

        // Row survived the rebuild; new columns have their defaults.
        let event = sqlx::query_as::<_, crate::db::models::Event>(
            "SELECT * FROM event WHERE uuid = 'uuid-1'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(event.name, "Kinderturnen");
        assert_eq!(event.category, None);
        assert_eq!(event.sequence, 0);
        assert_eq!(event.likes_count, 0);
        assert_eq!(event.announces_count, 0);
        assert_eq!(event.federate_after, None);
        assert_eq!(event.previous_start_time, None);

        // CHECK: end_time >= start_time is now enforced.
        let bad = sqlx::query(
            "INSERT INTO event (uuid, actor_id, name, start_time, end_time) VALUES ('uuid-2', ?, 'x', '2027-01-15T17:00:00Z', '2027-01-15T16:00:00Z')",
        )
        .bind(actor_id)
        .execute(&mut *conn)
        .await;
        assert!(bad.is_err(), "CHECK end_time >= start_time must reject");

        // Index of §5.3.
        let (idx,): (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE name = 'event_actor_start_idx'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert!(idx.contains("actor_id, start_time"), "{idx}");

        let fk: Vec<(i64,)> = sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        assert!(fk.is_empty(), "foreign key violations: {fk:?}");
    }

    /// Spec: §5.3 revision 5 – migration 5 creates the `note` table
    /// (uuid, actor_id, content, published, updated, deleted,
    /// likes_count, announces_count) with the §5.3 index
    /// `note(actor_id, published) WHERE deleted IS NULL` and the FK to
    /// `actor`.
    #[tokio::test]
    async fn migration5_note_table() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        let mut conn = pool.acquire().await.unwrap();

        migrator.run_to(20261215000000, &mut *conn).await.unwrap();
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem)
             VALUES ('group', 'tv-musterdorf', 'https://vereine.example/v/tv-musterdorf', 'TV Musterdorf', 'active', 'PRIVATE', 'PUBLIC')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();

        migrator.run(&mut *conn).await.unwrap();

        // Table exists with defaults; FK to actor enforced.
        sqlx::query(
            "INSERT INTO note (uuid, actor_id, content) VALUES ('uuid-1', (SELECT id FROM actor WHERE slug = 'tv-musterdorf'), 'Hallo Welt')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let note = sqlx::query_as::<_, crate::db::models::Note>(
            "SELECT * FROM note WHERE uuid = 'uuid-1'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(note.content, "Hallo Welt");
        assert!(note.published.ends_with('Z'));
        assert_eq!(note.updated, None);
        assert_eq!(note.deleted, None);
        assert_eq!(note.likes_count, 0);
        assert_eq!(note.announces_count, 0);

        let bad = sqlx::query("INSERT INTO note (uuid, actor_id) VALUES ('uuid-2', 9999)")
            .execute(&mut *conn)
            .await;
        assert!(bad.is_err(), "FK actor_id must reject unknown actor");

        // Index of §5.3.
        let (idx,): (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE name = 'note_actor_published_idx'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert!(idx.contains("actor_id, published"), "{idx}");

        let fk: Vec<(i64,)> = sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        assert!(fk.is_empty(), "foreign key violations: {fk:?}");
    }

    /// Spec: §5.3 revision 7 – migration 7 adds `account` (unique actor_id,
    /// unique lowercase email, `email_verified_at`, declaration/terms
    /// versions) and `session` (SHA-256 `id_hash` PK, `expires_at` index);
    /// FKs to `actor`/`account` with `ON DELETE CASCADE`.
    #[tokio::test]
    async fn migration7_account_session_tables() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        let mut conn = pool.acquire().await.unwrap();

        migrator.run_to(20261217000000, &mut *conn).await.unwrap();
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem)
             VALUES ('group', 'tv-musterdorf', 'https://vereine.example/v/tv-musterdorf', 'TV Musterdorf', 'active', 'PRIVATE', 'PUBLIC')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();

        migrator.run(&mut *conn).await.unwrap();

        // Account with a club actor; admin accounts have actor_id NULL.
        sqlx::query(
            "INSERT INTO account (actor_id, email, pw_hash, is_admin, email_verified_at)
             VALUES ((SELECT id FROM actor WHERE slug = 'tv-musterdorf'), 'vorstand@musterdorf.example', '$argon2id$v=19$m=47104,t=1,p=1$c29tZXNhbHQ$aGFzaA', 0, '2026-12-18T10:00:00Z')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let account = sqlx::query_as::<_, crate::db::models::Account>(
            "SELECT * FROM account WHERE email = 'vorstand@musterdorf.example'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert!(!account.is_admin);
        assert_eq!(account.email, "vorstand@musterdorf.example");
        assert!(account.email_verified_at.is_some());

        // Duplicate email rejected; unknown actor rejected.
        // The app stores emails lowercase (§5.3), so the UNIQUE holds there.
        let dup = sqlx::query(
            "INSERT INTO account (email, pw_hash) VALUES ('vorstand@musterdorf.example', 'x')",
        )
        .execute(&mut *conn)
        .await;
        assert!(dup.is_err(), "email must be unique");
        let bad = sqlx::query(
            "INSERT INTO account (actor_id, email, pw_hash) VALUES (9999, 'a@b.c', 'x')",
        )
        .execute(&mut *conn)
        .await;
        assert!(bad.is_err(), "FK actor_id must reject unknown actor");

        // Session row; CASCADE on account delete.
        sqlx::query(
            "INSERT INTO session (id_hash, account_id, expires_at) VALUES ('abc123', ?, '2027-01-01T00:00:00Z')",
        )
        .bind(account.id)
        .execute(&mut *conn)
        .await
        .unwrap();
        let (idx,): (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE name = 'session_expires_at_idx'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert!(idx.contains("expires_at"), "{idx}");
        sqlx::query("DELETE FROM account WHERE id = ?")
            .bind(account.id)
            .execute(&mut *conn)
            .await
            .unwrap();
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM session")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(n, 0, "session rows must cascade on account delete");

        let fk: Vec<(i64,)> = sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        assert!(fk.is_empty(), "foreign key violations: {fk:?}");
    }

    /// Spec: §5.3 revision 8 – migration 8 adds the append-only `audit_log`
    /// (`account_id ON DELETE SET NULL`, `at` index for the 1-year retention).
    #[tokio::test]
    async fn migration8_audit_log_table() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        let mut conn = pool.acquire().await.unwrap();

        migrator.run_to(20261218000000, &mut *conn).await.unwrap();
        sqlx::query("INSERT INTO account (email, pw_hash) VALUES ('admin@example.org', 'x')")
            .execute(&mut *conn)
            .await
            .unwrap();
        let (account_id,): (i64,) = sqlx::query_as("SELECT id FROM account LIMIT 1")
            .fetch_one(&mut *conn)
            .await
            .unwrap();

        migrator.run(&mut *conn).await.unwrap();

        let id = crate::db::audit::log(&pool, Some(account_id), "suspend", Some("tv-a"), "cli")
            .await
            .unwrap();
        assert!(id > 0);
        // CLI entry without account.
        crate::db::audit::log(&pool, None, "block", Some("spam.example"), "cli")
            .await
            .unwrap();
        // The entry survives deletion of the account (ON DELETE SET NULL).
        sqlx::query("DELETE FROM account WHERE id = ?")
            .bind(account_id)
            .execute(&mut *conn)
            .await
            .unwrap();
        let (aid,): (Option<i64>,) =
            sqlx::query_as("SELECT account_id FROM audit_log WHERE id = ?")
                .bind(id)
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert_eq!(aid, None);

        let (idx,): (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE name = 'audit_log_at_idx'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert!(idx.contains("at"), "{idx}");

        let fk: Vec<(i64,)> = sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        assert!(fk.is_empty(), "foreign key violations: {fk:?}");
    }
}

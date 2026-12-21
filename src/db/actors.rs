//! Queries and inserts for local actors (table `actor`).
//!
//! Spec: §5.3 Data model

use crate::config::Config;
use crate::db::models::Actor;
use activitypub_federation::http_signatures::Keypair;
use sqlx::{SqliteExecutor, SqlitePool};

/// Parameters for creating a club actor (`kind = 'group'`).
///
/// Spec: §5.3 `actor`, §5.5 (key pair for HTTP Signatures [Conv])
pub struct NewClub<'a> {
    pub slug: &'a str,
    pub name: &'a str,
    pub status: &'a str,
    pub summary: Option<&'a str>,
    pub category: Option<&'a str>,
    pub legal_form: Option<&'a str>,
    pub register_nr: Option<&'a str>,
    pub register_court: Option<&'a str>,
    pub website: Option<&'a str>,
    pub street: Option<&'a str>,
    pub postal_code: Option<&'a str>,
    pub locality: Option<&'a str>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Key pair generated with
    /// [`crate::federation::actors::generate_keypair`] when the club is
    /// created (spec §5.3, §5.5) [Conv].
    pub keys: &'a Keypair,
}

/// Inserts a club actor (`kind = 'group'`). The `ap_id` is `{base_url}/v/{slug}`.
/// `category` must be a §5.9.6 slug. Accepts a pool or a transaction (the
/// registration inserts actor and account in one, §5.11.1).
///
/// Spec: §5.3 `actor`, §5.2 URL scheme, §5.9.6 Categories
pub async fn insert_club(
    executor: impl sqlx::Executor<'_, Database = sqlx::Sqlite>,
    config: &Config,
    club: &NewClub<'_>,
) -> Result<Actor, crate::error::Error> {
    if let Some(category) = club.category {
        if crate::domain::category::Category::from_slug(category).is_none() {
            return Err(crate::error::Error::BadRequest(format!(
                "unknown category slug {category:?} (spec §5.9.6)"
            )));
        }
    }
    let ap_id = format!("{}/v/{}", config.base_url(), club.slug);
    sqlx::query_as::<_, Actor>(
        "INSERT INTO actor
            (kind, slug, ap_id, name, summary, category, legal_form, register_nr, register_court, website, street, postal_code, locality, lat, lon, status, private_key_pem, public_key_pem)
         VALUES ('group', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING *",
    )
    .bind(club.slug)
    .bind(&ap_id)
    .bind(club.name)
    .bind(club.summary.unwrap_or(""))
    .bind(club.category)
    .bind(club.legal_form)
    .bind(club.register_nr)
    .bind(club.register_court)
    .bind(club.website)
    .bind(club.street)
    .bind(club.postal_code)
    .bind(club.locality)
    .bind(club.lat)
    .bind(club.lon)
    .bind(club.status)
    .bind(&club.keys.private_key)
    .bind(&club.keys.public_key)
    .fetch_one(executor)
    .await
    .map_err(crate::error::Error::from)
}

/// Finds an actor by slug regardless of status.
///
/// Spec: §5.2 (`GET /v/{slug}` status table), §5.3 `actor`
pub async fn find_actor_by_slug(
    executor: impl SqliteExecutor<'_>,
    slug: &str,
) -> Result<Option<Actor>, sqlx::Error> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE slug = ?")
        .bind(slug)
        .fetch_optional(executor)
        .await
}

/// Finds an actor by slug if it is `active` (club or relay); `None` for
/// unknown, pending, suspended, rejected or deleted actors.
///
/// Spec: §5.2 (WebFinger, NodeInfo), §5.3 `actor.status`
pub async fn find_active_actor_by_slug(
    pool: &SqlitePool,
    slug: &str,
) -> Result<Option<Actor>, sqlx::Error> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE slug = ? AND status = 'active'")
        .bind(slug)
        .fetch_optional(pool)
        .await
}

/// Finds an actor by primary key.
///
/// Spec: §5.3 `actor`
pub async fn find_actor_by_id(
    executor: impl SqliteExecutor<'_>,
    id: i64,
) -> Result<Option<Actor>, sqlx::Error> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE id = ?")
        .bind(id)
        .fetch_optional(executor)
        .await
}

/// Finds an actor by its `ap_id` (`{base_url}/v/{slug}` or `{base_url}/relay`).
///
/// Spec: §5.3 `actor.ap_id`, §5.2 URL scheme
pub async fn find_actor_by_ap_id(
    pool: &SqlitePool,
    ap_id: &str,
) -> Result<Option<Actor>, sqlx::Error> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE ap_id = ?")
        .bind(ap_id)
        .fetch_optional(pool)
        .await
}

/// Ensures the relay actor row exists (`kind = 'relay'`, slug `relay`,
/// status `active`, freshly generated key pair); creates it on first start
/// if missing, because key generation needs code.
///
/// Spec: §5.3 Keys ("The relay row is created by migration or on first
/// start"), §5.4.2 Relay
pub async fn ensure_relay(pool: &SqlitePool, config: &Config) -> crate::error::Result<Actor> {
    if let Some(actor) = find_actor_by_slug(pool, "relay").await? {
        return Ok(actor);
    }
    let keys = crate::federation::actors::generate_keypair()?;
    let ap_id = format!("{}/relay", config.base_url());
    let actor = sqlx::query_as::<_, Actor>(
        "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem)
         VALUES ('relay', 'relay', ?, ?, 'active', ?, ?)
         RETURNING *",
    )
    .bind(&ap_id)
    .bind(&config.instance.name)
    .bind(&keys.private_key)
    .bind(&keys.public_key)
    .fetch_one(pool)
    .await?;
    Ok(actor)
}

/// Number of followers of a local actor (for `totalItems`).
///
/// Spec: §5.2 (`GET /v/{slug}/followers`), §5.3 `follower`
pub async fn count_followers(pool: &SqlitePool, local_actor_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM follower WHERE local_actor_id = ?")
        .bind(local_actor_id)
        .fetch_one(pool)
        .await
}

/// Number of active club actors (`kind = 'group'`), for NodeInfo user counts.
///
/// Spec: §5.2 NodeInfo, §5.3 `actor`
pub async fn count_active_clubs(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM actor WHERE kind = 'group' AND status = 'active'")
        .fetch_one(pool)
        .await
}

/// All active club actors: the routing of `Create{Note}` runs against them,
/// whichever inbox received the activity (§5.5.2). Clubs that are not
/// `active` (e.g. suspended) receive no items.
///
/// Spec: §5.5.2 Inbox routing (decided with issue #28)
pub async fn list_active_clubs(pool: &SqlitePool) -> Result<Vec<Actor>, sqlx::Error> {
    sqlx::query_as::<_, Actor>(
        "SELECT * FROM actor WHERE kind = 'group' AND status = 'active' ORDER BY id",
    )
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use activitypub_federation::http_signatures::Keypair;

    async fn test_pool() -> (tempfile::TempDir, sqlx::SqlitePool, Config) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("test.sqlite"))
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        let config = Config {
            domain: "vereine.example".to_owned(),
            listen: "127.0.0.1:0".parse().unwrap(),
            data_dir: dir.path().to_owned(),
            admin_email: "admin@vereine.example".to_owned(),
            debug: false,
            instance: Default::default(),
            web: Default::default(),
            smtp: None,
            limits: Default::default(),
            backup: Default::default(),
            legal: None,
            feeds: Default::default(),
        };
        (dir, pool, config)
    }

    fn keys() -> Keypair {
        Keypair {
            private_key: "PRIVATE".to_owned(),
            public_key: "PUBLIC".to_owned(),
        }
    }

    fn new_club<'a>(
        slug: &'a str,
        name: &'a str,
        status: &'a str,
        keys: &'a Keypair,
    ) -> NewClub<'a> {
        NewClub {
            slug,
            name,
            status,
            summary: None,
            category: None,
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: None,
            postal_code: None,
            locality: None,
            lat: None,
            lon: None,
            keys,
        }
    }

    /// Spec: §5.3 – `insert_club` stores slug, name, ap_id, status and keys;
    /// ap_id is `{base_url}/v/{slug}`.
    #[tokio::test]
    async fn insert_club_stores_actor_row() {
        let (_dir, pool, config) = test_pool().await;
        let keys = keys();
        let mut club = new_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active", &keys);
        club.summary = Some("<p>Turnen</p>");
        club.category = Some("sports");
        club.street = Some("Musterstraße 1");
        club.postal_code = Some("66111");
        club.locality = Some("Saarbrücken");
        club.lat = Some(49.23);
        club.lon = Some(7.0);
        let actor = insert_club(&pool, &config, &club).await.unwrap();
        assert_eq!(actor.kind, "group");
        assert_eq!(actor.slug, "tv-musterdorf");
        assert_eq!(actor.ap_id, "https://vereine.example/v/tv-musterdorf");
        assert_eq!(actor.status, "active");
        assert_eq!(actor.private_key_pem.as_deref(), Some("PRIVATE"));
        assert_eq!(actor.public_key_pem, "PUBLIC");
        assert_eq!(actor.lat, Some(49.23));

        // Lookup: active actor found by slug, pending not.
        assert!(find_active_actor_by_slug(&pool, "tv-musterdorf")
            .await
            .unwrap()
            .is_some());
        insert_club(
            &pool,
            &config,
            &new_club("pending-club", "Pending", "pending", &keys),
        )
        .await
        .unwrap();
        assert!(find_active_actor_by_slug(&pool, "pending-club")
            .await
            .unwrap()
            .is_none());
    }

    /// Spec: §5.2 followers, §5.2 NodeInfo – counts.
    #[tokio::test]
    async fn counts_for_followers_and_nodeinfo() {
        let (_dir, pool, config) = test_pool().await;
        let keys = keys();
        let actor = insert_club(
            &pool,
            &config,
            &new_club("tv-musterdorf", "TV Musterdorf", "active", &keys),
        )
        .await
        .unwrap();
        assert_eq!(count_followers(&pool, actor.id).await.unwrap(), 0);
        assert_eq!(count_active_clubs(&pool).await.unwrap(), 1);

        sqlx::query(
            "INSERT INTO follower (local_actor_id, remote_actor_id, follow_activity_id)
             VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/follows/1'),
                    (?, 'https://mobilizon.example/groups/xy', 'https://mobilizon.example/follows/2')",
        )
        .bind(actor.id)
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(count_followers(&pool, actor.id).await.unwrap(), 2);
    }
}

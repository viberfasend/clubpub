//! Queries for the map and feed selection (§5.9.1 parameters, §5.9.2
//! visibility and window test).
//!
//! Spec: §5.9.1, §5.9.2, §5.9.3–§5.9.5

use crate::db::models::{Actor, Event, Note};
use sqlx::SqlitePool;

/// Lists the events of the window: club active, not deleted, window test
/// `COALESCE(end_time, start_time) >= from AND start_time < to_end` (§5.9.2),
/// optionally restricted to one club and to effective categories
/// (`COALESCE(event.category, club.category, 'other')`), ordered by
/// `start_time`, then `uuid` (§5.9.3). `from`/`to_end` are RFC 3339 UTC;
/// `None` disables the window (RSS default, §5.9.5).
///
/// Spec: §5.9.1, §5.9.2, §5.9.3
pub async fn list_feed_events(
    pool: &SqlitePool,
    club_id: Option<i64>,
    categories: Option<&[String]>,
    from: Option<&str>,
    to_end: Option<&str>,
) -> Result<Vec<Event>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT e.* FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE a.status = 'active' AND a.kind = 'group' AND e.deleted IS NULL",
    );
    let mut args: Vec<String> = Vec::new();
    if let Some(club) = club_id {
        sql.push_str(" AND e.actor_id = ?");
        args.push(club.to_string());
    }
    if let Some(cats) = categories {
        if !cats.is_empty() {
            let placeholders = vec!["?"; cats.len()].join(", ");
            sql.push_str(&format!(
                " AND COALESCE(e.category, a.category, 'other') IN ({placeholders})"
            ));
            args.extend(cats.iter().cloned());
        }
    }
    if let Some(from) = from {
        sql.push_str(" AND COALESCE(e.end_time, e.start_time) >= ? AND e.start_time < ?");
        args.push(from.to_owned());
        args.push(to_end.unwrap_or("9999-12-31T23:59:59Z").to_owned());
    }
    sql.push_str(" ORDER BY e.start_time ASC, e.uuid ASC");
    let mut query = sqlx::query_as::<_, Event>(sqlx::AssertSqlSafe(sql));
    for arg in args {
        query = query.bind(arg);
    }
    query.fetch_all(pool).await
}

/// Lists the active clubs with coordinates (both set), ordered by `slug`
/// (§5.9.3). Only used by the map; dates never remove clubs (§5.9.1).
///
/// Spec: §5.9.2, §5.9.3
pub async fn list_map_clubs(pool: &SqlitePool) -> Result<Vec<Actor>, sqlx::Error> {
    sqlx::query_as::<_, Actor>(
        "SELECT * FROM actor
         WHERE kind = 'group' AND status = 'active'
           AND lat IS NOT NULL AND lon IS NOT NULL
         ORDER BY slug ASC",
    )
    .fetch_all(pool)
    .await
}

/// Lists the notes of active clubs, not deleted, newest `published` first,
/// optionally restricted to one club. No date window (RSS default, §5.9.5).
/// Replies to inbox items are omitted (§5.9.5, §5.10.3).
///
/// Spec: §5.9.5
pub async fn list_feed_notes(
    pool: &SqlitePool,
    club_id: Option<i64>,
) -> Result<Vec<Note>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT n.* FROM note n JOIN actor a ON a.id = n.actor_id
         WHERE a.status = 'active' AND a.kind = 'group' AND n.deleted IS NULL
           AND n.in_reply_to IS NULL",
    );
    if let Some(club) = club_id {
        sql.push_str(" AND n.actor_id = ?");
        let query = sqlx::query_as::<_, Note>(sqlx::AssertSqlSafe(format!(
            "{sql} ORDER BY n.published DESC, n.uuid DESC"
        )))
        .bind(club);
        return query.fetch_all(pool).await;
    }
    sqlx::query_as::<_, Note>(sqlx::AssertSqlSafe(format!(
        "{sql} ORDER BY n.published DESC, n.uuid DESC"
    )))
    .fetch_all(pool)
    .await
}

/// Counts the upcoming events of each active club (`upcoming_event_count`,
/// §5.9.3): not deleted, not cancelled, still running or upcoming
/// (`COALESCE(end_time, start_time) >= now`, §5.9.2).
///
/// Spec: §5.9.2, §5.9.3
pub async fn count_upcoming_events_by_club(
    pool: &SqlitePool,
    now: &str,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.actor_id, COUNT(*) FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE a.status = 'active' AND a.kind = 'group'
           AND e.deleted IS NULL AND e.status != 'cancelled'
           AND COALESCE(e.end_time, e.start_time) >= ?
         GROUP BY e.actor_id",
    )
    .bind(now)
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connect;

    async fn pool_with_club() -> (tempfile::TempDir, SqlitePool, i64) {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("test.sqlite")).await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO actor (kind, slug, ap_id, name, status, category, private_key_pem, public_key_pem, locality, postal_code, lat, lon)
             VALUES ('group', 'tv-musterdorf', 'https://vereine.example/v/tv-musterdorf', 'TV Musterdorf', 'active', 'sports', 'PRIVATE', 'PUBLIC', 'Musterdorf', '66123', 49.23, 7.0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let (id,): (i64,) = sqlx::query_as("SELECT id FROM actor WHERE slug = 'tv-musterdorf'")
            .fetch_one(&pool)
            .await
            .unwrap();
        (dir, pool, id)
    }

    struct Ev<'a> {
        uuid: &'a str,
        start: &'a str,
        end: Option<&'a str>,
        status: &'a str,
        deleted: bool,
        all_day: bool,
        category: Option<&'a str>,
    }

    async fn insert_event(pool: &SqlitePool, club: i64, ev: Ev<'_>) {
        sqlx::query(
            "INSERT INTO event (uuid, actor_id, name, start_time, end_time, status, all_day, category, timezone, deleted)
             VALUES (?, ?, 'Event', ?, ?, ?, ?, ?, 'Europe/Berlin', ?)",
        )
        .bind(ev.uuid)
        .bind(club)
        .bind(ev.start)
        .bind(ev.end)
        .bind(ev.status)
        .bind(ev.all_day)
        .bind(ev.category)
        .bind(if ev.deleted { Some("2026-12-15T10:00:00Z") } else { None })
        .execute(pool)
        .await
        .unwrap();
    }

    /// Spec: §5.9.2 window test `COALESCE(end_time, start_time) >= from AND
    /// start_time < to+1 day`, incl. DST days (Europe/Berlin) and all-day
    /// events (stored as local midnights in UTC, §5.3), category filter on the
    /// effective category and the per-club restriction.
    #[tokio::test]
    async fn window_test_categories_and_club_filter() {
        let (_dir, pool, club) = pool_with_club().await;
        // All-day event over the spring DST change 2027-03-28 (23 h day):
        // stored 2027-03-27 local midnight = 2027-03-26T23:00:00Z,
        // end (exclusive) 2027-03-29 local midnight = 2027-03-28T22:00:00Z.
        insert_event(
            &pool,
            club,
            Ev {
                uuid: "allday-dst",
                start: "2027-03-26T23:00:00Z",
                end: Some("2027-03-28T22:00:00Z"),
                status: "scheduled",
                deleted: false,
                all_day: true,
                category: None,
            },
        )
        .await;
        // Timed event inside the window.
        insert_event(
            &pool,
            club,
            Ev {
                uuid: "timed-in",
                start: "2027-03-28T10:00:00Z",
                end: Some("2027-03-28T12:00:00Z"),
                status: "scheduled",
                deleted: false,
                all_day: false,
                category: Some("music"),
            },
        )
        .await;
        // Running event that started before the window but ends inside it.
        insert_event(
            &pool,
            club,
            Ev {
                uuid: "running",
                start: "2027-03-25T22:00:00Z",
                end: Some("2027-03-27T23:00:00Z"),
                status: "scheduled",
                deleted: false,
                all_day: false,
                category: None,
            },
        )
        .await;
        // Starts after the window.
        insert_event(
            &pool,
            club,
            Ev {
                uuid: "late",
                start: "2027-04-02T10:00:00Z",
                end: None,
                status: "scheduled",
                deleted: false,
                all_day: false,
                category: None,
            },
        )
        .await;
        // Cancelled and deleted: the window test does not exclude them here
        // (feeds filter cancelled separately, §5.9.3/§5.9.5).
        insert_event(
            &pool,
            club,
            Ev {
                uuid: "cancelled",
                start: "2027-03-28T10:00:00Z",
                end: None,
                status: "cancelled",
                deleted: false,
                all_day: false,
                category: None,
            },
        )
        .await;
        insert_event(
            &pool,
            club,
            Ev {
                uuid: "deleted",
                start: "2027-03-28T10:00:00Z",
                end: None,
                status: "scheduled",
                deleted: true,
                all_day: false,
                category: None,
            },
        )
        .await;

        // Window 2027-03-26..2027-03-28 (local), i.e. UTC
        // [2027-03-25T23:00:00Z, 2027-03-29T22:00:00Z).
        let events = list_feed_events(
            &pool,
            None,
            None,
            Some("2027-03-25T23:00:00Z"),
            Some("2027-03-29T22:00:00Z"),
        )
        .await
        .unwrap();
        let uuids: Vec<&str> = events.iter().map(|e| e.uuid.as_str()).collect();
        assert_eq!(
            uuids,
            vec!["running", "allday-dst", "cancelled", "timed-in"],
            "window + order; deleted excluded"
        );
        assert!(!uuids.contains(&"late"));

        // Category filter on the effective category (event's, else club's).
        let music = vec!["music".to_owned()];
        let events = list_feed_events(
            &pool,
            None,
            Some(&music),
            Some("2027-03-25T23:00:00Z"),
            Some("2027-03-29T22:00:00Z"),
        )
        .await
        .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].uuid, "timed-in");

        // Per-club restriction.
        let events = list_feed_events(&pool, Some(club), None, None, None)
            .await
            .unwrap();
        assert_eq!(events.len(), 5, "no window, deleted excluded");
        let events = list_feed_events(&pool, Some(9999), None, None, None)
            .await
            .unwrap();
        assert!(events.is_empty());
    }

    /// Spec: §5.9.2 – a running multi-day event stays visible until it ends,
    /// also across a fall-back DST day (25 h day, 2027-10-31).
    #[tokio::test]
    async fn running_event_visible_until_end_across_dst() {
        let (_dir, pool, club) = pool_with_club().await;
        // All-day 2027-10-30..2027-10-31 inclusive: end exclusive =
        // local midnight 2027-11-01 CEST→CET = 2027-10-31T23:00:00Z.
        insert_event(
            &pool,
            club,
            Ev {
                uuid: "allday-fall",
                start: "2027-10-29T22:00:00Z",
                end: Some("2027-10-31T23:00:00Z"),
                status: "scheduled",
                deleted: false,
                all_day: true,
                category: None,
            },
        )
        .await;
        // Window ending on 2027-10-31 local: to_end = 2027-11-01 local midnight = 2027-10-31T23:00:00Z.
        let events = list_feed_events(
            &pool,
            None,
            None,
            Some("2027-10-30T00:00:00Z"),
            Some("2027-10-31T23:00:00Z"),
        )
        .await
        .unwrap();
        assert_eq!(
            events.len(),
            1,
            "still running at the window end (inclusive end check)"
        );
        // One second later (window to 2027-11-01): the event ended exactly at
        // the boundary – COALESCE(end) >= from and start < to_end still hold.
        let events = list_feed_events(
            &pool,
            None,
            None,
            Some("2027-10-30T00:00:00Z"),
            Some("2027-11-01T22:00:00Z"),
        )
        .await
        .unwrap();
        assert_eq!(events.len(), 1);
        // Window starting after the end: gone.
        let events = list_feed_events(
            &pool,
            None,
            None,
            Some("2027-11-01T00:00:00Z"),
            Some("2027-11-02T23:00:00Z"),
        )
        .await
        .unwrap();
        assert!(events.is_empty());
    }
}

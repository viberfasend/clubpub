//! Reactions of remote actors to own events and notes (`object_reaction`).
//!
//! `Like` and `Announce` insert one row per (object, remote actor, kind);
//! `Undo`, the actor's self-`Delete` and the deletion of the object remove
//! rows. After every change the object's `likes_count` and
//! `announces_count` are recounted from this table, so duplicates and
//! repeated `Undo`s change the counters exactly once (AC-16).
//!
//! Spec: §5.5.1 (Like, Announce, Undo), §5.3 `object_reaction`, §5.13.2

use sqlx::SqlitePool;

/// Kind of a reaction: `like` (`Like`) or `announce` (`Announce`).
///
/// Spec: §5.3 `object_reaction.kind`, §5.5.1
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReactionKind {
    Like,
    Announce,
}

impl ReactionKind {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            ReactionKind::Like => "like",
            ReactionKind::Announce => "announce",
        }
    }

    /// From an AS2 activity type (`Like`, `Announce`).
    ///
    /// Spec: §5.5.1
    pub fn from_activity_type(kind: &str) -> Option<Self> {
        match kind {
            "Like" => Some(ReactionKind::Like),
            "Announce" => Some(ReactionKind::Announce),
            _ => None,
        }
    }
}

/// An own object a reaction can refer to: an event (`/e/{uuid}`) or a note
/// (`/n/{uuid}`) under this instance's base URL.
///
/// Spec: §5.2 (object routes), §5.5.1 ("of an own object")
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnObject {
    Event(String),
    Note(String),
}

impl OwnObject {
    /// Parses `uri` as `{base_url}/e/{uuid}` or `{base_url}/n/{uuid}`; any
    /// other URI (remote objects, other paths, fragments) is `None`.
    ///
    /// Spec: §5.2, §5.5.1
    pub fn parse(base_url: &str, uri: &str) -> Option<Self> {
        let rest = uri.strip_prefix(base_url)?;
        let (kind, uuid) = rest.strip_prefix('/')?.split_once('/')?;
        if uuid.is_empty() || uuid.contains(['/', '#', '?']) {
            return None;
        }
        match kind {
            "e" => Some(OwnObject::Event(uuid.to_owned())),
            "n" => Some(OwnObject::Note(uuid.to_owned())),
            _ => None,
        }
    }

    /// Parses a stored `object_uri` (only own objects are stored, so the
    /// path alone decides).
    fn from_stored(uri: &str) -> Option<Self> {
        let url = url::Url::parse(uri).ok()?;
        let origin = url.origin().ascii_serialization();
        Self::parse(&origin, uri)
    }

    fn uuid(&self) -> &str {
        match self {
            OwnObject::Event(uuid) | OwnObject::Note(uuid) => uuid,
        }
    }
}

/// Recounts `likes_count` and `announces_count` of the object behind
/// `object_uri` from `object_reaction`.
async fn recount(conn: &mut sqlx::SqliteConnection, object_uri: &str) -> Result<(), sqlx::Error> {
    let Some(object) = OwnObject::from_stored(object_uri) else {
        return Ok(());
    };
    let sql = match object {
        OwnObject::Event(_) => {
            "UPDATE event SET
               likes_count = (SELECT COUNT(*) FROM object_reaction WHERE object_uri = ?1 AND kind = 'like'),
               announces_count = (SELECT COUNT(*) FROM object_reaction WHERE object_uri = ?1 AND kind = 'announce')
             WHERE uuid = ?2"
        }
        OwnObject::Note(_) => {
            "UPDATE note SET
               likes_count = (SELECT COUNT(*) FROM object_reaction WHERE object_uri = ?1 AND kind = 'like'),
               announces_count = (SELECT COUNT(*) FROM object_reaction WHERE object_uri = ?1 AND kind = 'announce')
             WHERE uuid = ?2"
        }
    };
    sqlx::query(sql)
        .bind(object_uri)
        .bind(object.uuid())
        .execute(conn)
        .await?;
    Ok(())
}

/// Stores a `Like`/`Announce` of `actor` for the own, not deleted object
/// `object_uri` and recounts its counters. A second reaction of the same
/// kind by the same actor is ignored. Returns `true` if a row was inserted;
/// `false` for duplicates and for objects that are not own or deleted.
///
/// Spec: §5.5.1 (Like, Announce of an own object), AC-16
pub async fn add_reaction(
    pool: &SqlitePool,
    base_url: &str,
    object_uri: &str,
    actor: &str,
    kind: ReactionKind,
    activity_id: &str,
) -> Result<bool, sqlx::Error> {
    let Some(object) = OwnObject::parse(base_url, object_uri) else {
        return Ok(false);
    };
    let mut tx = crate::db::begin_write(pool).await?;
    let sql = match object {
        OwnObject::Event(_) => "SELECT 1 FROM event WHERE uuid = ? AND deleted IS NULL",
        OwnObject::Note(_) => "SELECT 1 FROM note WHERE uuid = ? AND deleted IS NULL",
    };
    let live = sqlx::query_scalar::<_, i64>(sql)
        .bind(object.uuid())
        .fetch_optional(&mut *tx)
        .await?;
    if live.is_none() {
        return Ok(false);
    }
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO object_reaction (object_uri, remote_actor_id, kind, activity_id)
         VALUES (?, ?, ?, ?)",
    )
    .bind(object_uri)
    .bind(actor)
    .bind(kind.as_str())
    .bind(activity_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if inserted {
        recount(&mut tx, object_uri).await?;
    }
    tx.commit().await?;
    Ok(inserted)
}

/// Which reactions [`remove_where`] deletes: a `SELECT DISTINCT object_uri`
/// and a `DELETE` with the same `WHERE` clause and bind values.
struct Filter {
    select: &'static str,
    delete: &'static str,
}

const BY_ACTIVITY: Filter = Filter {
    select: "SELECT DISTINCT object_uri FROM object_reaction WHERE remote_actor_id = ? AND activity_id = ?",
    delete: "DELETE FROM object_reaction WHERE remote_actor_id = ? AND activity_id = ?",
};
const BY_REACTION: Filter = Filter {
    select: "SELECT DISTINCT object_uri FROM object_reaction WHERE remote_actor_id = ? AND object_uri = ? AND kind = ?",
    delete: "DELETE FROM object_reaction WHERE remote_actor_id = ? AND object_uri = ? AND kind = ?",
};
const BY_ACTOR: Filter = Filter {
    select: "SELECT DISTINCT object_uri FROM object_reaction WHERE remote_actor_id = ?",
    delete: "DELETE FROM object_reaction WHERE remote_actor_id = ?",
};
const BY_OBJECT: Filter = Filter {
    select: "SELECT DISTINCT object_uri FROM object_reaction WHERE object_uri = ?",
    delete: "DELETE FROM object_reaction WHERE object_uri = ?",
};

/// Deletes the reactions selected by `filter` (with its bind values) and
/// recounts every affected object.
async fn remove_where(
    pool: &SqlitePool,
    filter: Filter,
    binds: &[&str],
) -> Result<u64, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    let mut query = sqlx::query_scalar::<_, String>(filter.select);
    for bind in binds {
        query = query.bind(*bind);
    }
    let uris = query.fetch_all(&mut *tx).await?;
    if uris.is_empty() {
        return Ok(0);
    }
    let mut query = sqlx::query(filter.delete);
    for bind in binds {
        query = query.bind(*bind);
    }
    let removed = query.execute(&mut *tx).await?.rows_affected();
    for uri in uris {
        recount(&mut tx, &uri).await?;
    }
    tx.commit().await?;
    Ok(removed)
}

/// `Undo` with the reaction's activity id: deletes the reaction of `actor`
/// with that `activity_id` and recounts. Returns the number of removed rows
/// (0 for unknown ids and repeated `Undo`s).
///
/// Spec: §5.5.1 (Undo{Like}, Undo{Announce}), AC-16
pub async fn remove_by_activity(
    pool: &SqlitePool,
    actor: &str,
    activity_id: &str,
) -> Result<u64, sqlx::Error> {
    remove_where(pool, BY_ACTIVITY, &[actor, activity_id]).await
}

/// `Undo` with an embedded reaction whose id is unknown: deletes the
/// reaction of `actor` of `kind` on `object_uri` and recounts.
///
/// Spec: §5.5.1 (Undo{Like}, Undo{Announce}), AC-16
pub async fn remove_reaction(
    pool: &SqlitePool,
    actor: &str,
    object_uri: &str,
    kind: ReactionKind,
) -> Result<u64, sqlx::Error> {
    remove_where(pool, BY_REACTION, &[actor, object_uri, kind.as_str()]).await
}

/// Deletes all reactions of a remote actor (self-`Delete`, fetched `410`)
/// and recounts the affected objects.
///
/// Spec: §5.5.1 (Delete of an actor by itself), §5.13.2
pub async fn remove_by_actor(pool: &SqlitePool, actor: &str) -> Result<u64, sqlx::Error> {
    remove_where(pool, BY_ACTOR, &[actor]).await
}

/// Deletes all reactions to an object (the object was deleted or purged).
///
/// Spec: §5.13.2 (reactions until deletion of the object)
pub async fn remove_by_object(pool: &SqlitePool, object_uri: &str) -> Result<u64, sqlx::Error> {
    remove_where(pool, BY_OBJECT, &[object_uri]).await
}

/// Deletes all reactions to the events and notes of a club (club purge,
/// §5.11.5); the object rows are deleted right after, so no recount.
///
/// Spec: §5.13.2 (reactions until deletion of the object), §5.11.5
pub async fn remove_for_club(
    pool: &SqlitePool,
    base_url: &str,
    club_id: i64,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "DELETE FROM object_reaction WHERE object_uri IN (
           SELECT ?1 || '/e/' || uuid FROM event WHERE actor_id = ?2
           UNION ALL
           SELECT ?1 || '/n/' || uuid FROM note WHERE actor_id = ?2)",
    )
    .bind(base_url)
    .bind(club_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://vereine.example";

    #[test]
    fn own_object_parsing() {
        assert_eq!(
            OwnObject::parse(BASE, "https://vereine.example/e/abc"),
            Some(OwnObject::Event("abc".into()))
        );
        assert_eq!(
            OwnObject::parse(BASE, "https://vereine.example/n/abc"),
            Some(OwnObject::Note("abc".into()))
        );
        for other in [
            "https://other.example/e/abc",
            "https://vereine.example.evil/e/abc",
            "https://vereine.example/v/abc",
            "https://vereine.example/e/",
            "https://vereine.example/e/abc#create",
            "https://vereine.example/e/abc/x",
        ] {
            assert_eq!(OwnObject::parse(BASE, other), None, "{other}");
        }
    }
}

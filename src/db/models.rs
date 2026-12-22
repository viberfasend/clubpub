//! Row types of the tables from the first migration.
//!
//! Spec: §5.3 Data model

use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// Instance metadata (exactly one row).
///
/// Spec: §5.3 `instance`
#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct Instance {
    pub id: i64,
    pub domain: String,
    pub name: String,
    pub description: String,
    pub default_timezone: String,
    pub created_at: String,
}

/// Local actor: club (`group`) or relay (`relay`).
///
/// Spec: §5.3 `actor` (revision 2), §5.4 Outgoing objects
#[derive(Debug, Clone, FromRow)]
pub struct Actor {
    pub id: i64,
    pub kind: String,
    pub slug: String,
    pub ap_id: String,
    pub name: String,
    pub summary: String,
    pub category: Option<String>,
    pub legal_form: Option<String>,
    pub register_nr: Option<String>,
    pub register_court: Option<String>,
    pub website: Option<String>,
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub locality: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub osm_ref: Option<String>,
    pub status: String,
    pub status_reason: Option<String>,
    pub approved_at: Option<String>,
    pub discoverable: bool,
    /// NULL after the deletion has been delivered (§5.3).
    pub private_key_pem: Option<String>,
    pub public_key_pem: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Event.
///
/// Spec: §5.3 `event`, §5.4 Event
#[derive(Debug, Clone, FromRow)]
pub struct Event {
    pub uuid: String,
    pub actor_id: i64,
    pub name: String,
    pub content: String,
    /// NULL = the club's category (§5.9.6 slug).
    pub category: Option<String>,
    pub start_time: String,
    pub end_time: Option<String>,
    /// Set on the first postponement, FEP-8a8e (§5.4.3).
    pub previous_start_time: Option<String>,
    /// Coalescing of `Update{Event}` (§5.11.3): NULL = federate immediately.
    pub federate_after: Option<String>,
    pub timezone: String,
    pub all_day: bool,
    pub status: String,
    pub location_name: Option<String>,
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub locality: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Incremented on every federated change (§5.4.5 activity ids).
    pub sequence: i64,
    pub likes_count: i64,
    pub announces_count: i64,
    pub published: String,
    pub updated: Option<String>,
    pub deleted: Option<String>,
}

/// Follower of a local actor.
///
/// Spec: §5.3 `follower`, §5.5 Follow
#[derive(Debug, Clone, FromRow)]
pub struct Follower {
    pub id: i64,
    pub local_actor_id: i64,
    pub remote_actor_id: String,
    /// Personal inbox of the remote actor (migration 3).
    pub inbox: Option<String>,
    /// Shared inbox of the remote actor, if any (migration 3).
    pub shared_inbox: Option<String>,
    pub follow_activity_id: String,
    pub created_at: String,
}

/// Announcement (`Note`): `content` is the plain-text source, the HTML for
/// AS2 is generated on output (§5.11.4).
///
/// Spec: §5.3 `note`, §5.4.4 Announcement
#[derive(Debug, Clone, FromRow)]
pub struct Note {
    pub uuid: String,
    pub actor_id: i64,
    pub content: String,
    pub published: String,
    pub updated: Option<String>,
    pub deleted: Option<String>,
    pub likes_count: i64,
    pub announces_count: i64,
    /// Number of edits; part of the `Update{Note}` id (§5.4.5).
    pub sequence: i64,
    /// Due time of the coalesced `Update{Note}` (§5.11.3).
    pub federate_after: Option<String>,
    /// The remote object this note answers (§5.5.2); `None` for ordinary
    /// announcements.
    pub in_reply_to: Option<String>,
    /// Author of `in_reply_to` (a `remote_actor` id).
    pub reply_to_actor_id: Option<String>,
    /// The author's `@user@host`, if known.
    pub reply_to_handle: Option<String>,
}

/// Account: one login per club, or an admin (`actor_id` NULL, §5.1).
///
/// Spec: §5.3 `account`, §5.11.1, §5.11.2
#[derive(Debug, Clone, FromRow)]
pub struct Account {
    pub id: i64,
    pub actor_id: Option<i64>,
    pub email: String,
    /// Argon2id PHC string (§5.11.2).
    pub pw_hash: String,
    pub is_admin: bool,
    pub email_verified_at: Option<String>,
    pub declaration: String,
    pub declaration_version: String,
    pub terms_version: String,
    pub declared_at: Option<String>,
    pub created_at: String,
    pub last_login_at: Option<String>,
}

/// Session: only the SHA-256 of the cookie value is stored (§5.11.2, ADR
/// 0011).
///
/// Spec: §5.3 `session`, §5.11.2
#[derive(Debug, Clone, FromRow)]
pub struct Session {
    pub id_hash: String,
    pub account_id: i64,
    pub created_at: String,
    pub last_seen_at: String,
    pub expires_at: String,
}

/// Job in the persistent delivery queue.
///
/// Spec: §5.3 `delivery_job`, §5.6 Delivery, ADR 0004
#[derive(Debug, Clone, FromRow)]
pub struct DeliveryJob {
    pub id: i64,
    pub actor_id: i64,
    /// Id of the delivered activity (migration 3), NULL for legacy rows.
    pub activity_id: Option<String>,
    pub inbox_url: String,
    /// Lowercased host of `inbox_url` (migration 3), NULL for legacy rows.
    pub host: Option<String>,
    pub payload: String,
    pub attempts: i64,
    pub next_attempt_at: String,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: String,
}

/// Cached remote actor.
///
/// Spec: §5.3 `remote_actor`, §5.5.4 (filled when the library fetches an actor),
/// §5.13 (purged 30 days after `last_used_at`)
#[derive(Debug, Clone, FromRow)]
pub struct RemoteActor {
    /// Actor URI (primary key).
    pub id: String,
    pub kind: String,
    pub preferred_username: Option<String>,
    pub name: Option<String>,
    pub inbox: String,
    pub shared_inbox: Option<String>,
    pub public_key_id: Option<String>,
    pub public_key_pem: Option<String>,
    pub fetched_at: String,
    pub last_used_at: String,
}

/// Entry in the persistent inbound queue.
///
/// Spec: §5.3 `inbox_queue`, §5.5.4 step 8, ADR 0010 (kept 7 days, §5.13)
#[derive(Debug, Clone, FromRow)]
pub struct InboxQueueItem {
    pub id: i64,
    pub activity_json: String,
    /// Target club, NULL = shared inbox.
    pub target_actor_id: Option<i64>,
    pub received_at: String,
    pub attempts: i64,
    pub next_attempt_at: String,
    pub status: String,
    pub last_error: Option<String>,
}

/// Inbox item: one remote Note routed to one club.
///
/// Spec: §5.3 `inbox_item`, §5.5.1–§5.5.2 (routing), §5.13.2 (retention)
#[derive(Debug, Clone, FromRow)]
pub struct InboxItem {
    pub id: i64,
    pub activity_id: String,
    /// The remote Note's id.
    pub object_id: String,
    /// The club the item belongs to.
    pub actor_id: i64,
    /// `mention` or `reply` (§5.5.2).
    pub kind: String,
    /// The sender (a `remote_actor` id).
    pub remote_actor_id: String,
    /// The remote Note reduced to `id`, `url?`, `content?` (sanitized per
    /// §5.11.4) and `inReplyTo?`, as JSON (§5.3).
    pub object_json: String,
    pub private: bool,
    pub received_at: String,
    pub read: bool,
}

/// Blocked domain.
///
/// Spec: §5.3 `domain_block`, §5.11.5
#[derive(Debug, Clone, FromRow)]
pub struct DomainBlock {
    pub domain: String,
    pub reason: Option<String>,
    pub public_note: Option<String>,
    pub created_at: String,
    pub created_by: Option<String>,
}

/// A queued mail of the durable queue (§5.11.7, ADR 0019).
///
/// Spec: §5.3 `mail_job`
#[derive(Debug, Clone, FromRow)]
pub struct MailJob {
    pub id: i64,
    pub kind: String,
    pub to_address: String,
    pub subject: String,
    pub body: String,
    pub attempts: i64,
    pub next_attempt_at: String,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: String,
}

/// A mail without SMTP or after failed sends (§5.11.1, §5.11.7), kept for
/// the admin and purged after 7 days (§5.13.2). The endpoint
/// `GET /api/v1/admin/mail` (§5.10.3) is not built yet.
///
/// Spec: §5.3 `pending_mail`
#[derive(Debug, Clone, FromRow)]
pub struct PendingMail {
    pub id: i64,
    pub kind: String,
    pub to_address: String,
    pub subject: String,
    pub body: String,
    pub created_at: String,
}

/// A single-use token (email verification, email change, password reset).
///
/// Spec: §5.3 `token`, §5.11.2
#[derive(Debug, Clone, FromRow)]
pub struct Token {
    pub hash: String,
    pub account_id: i64,
    pub purpose: String,
    pub new_email: Option<String>,
    pub expires_at: String,
    pub used_at: Option<String>,
}

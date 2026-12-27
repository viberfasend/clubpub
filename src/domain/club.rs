//! Club profile changes: `update_club_profile` – the domain function the API
//! (slice P7) will call for `PATCH /api/v1/me/club` (`ClubPatch`, §5.10.5).
//! If any field shown in the Group object (§5.4.1) changed, an `Update{Group}`
//! (id `{actor id}#update-{unix_ms}`, §5.4.5) is federated to the club
//! followers [Spec 7.3]. `slug` is immutable.
//!
//! Spec: §5.10.5 `ClubPatch`, §5.4.1, §5.11.6, §5.6

use crate::db::actors::find_actor_by_id;
use crate::db::models::Actor;
use crate::domain::category::Category;
use crate::domain::error::{DomainError, DomainResult};
use crate::domain::events::validate_coordinates;
use crate::domain::text::MAX_CLUB_SUMMARY;
use crate::federation::actors::group_from_actor;
use crate::federation::FedData;
use chrono::Utc;

/// Maximum length of a club name (characters).
///
/// Spec: §5.11.1 (fields: club name max 100), §5.10.5 `ClubPatch`
pub const MAX_CLUB_NAME: usize = 100;

/// Whether a slug is taken by any actor, across every status (§5.3: pending
/// and active are obvious; a rejected slug is reserved until 30 days after
/// rejection, a deleted one never reused), within the caller's transaction.
///
/// Spec: §5.3, §5.11.1 step 1
pub async fn slug_taken_tx(conn: &mut sqlx::SqliteConnection, slug: &str) -> DomainResult<bool> {
    let found: Option<i64> = sqlx::query_scalar("SELECT id FROM actor WHERE slug = ?")
        .bind(slug)
        .fetch_optional(conn)
        .await
        .map_err(DomainError::internal)?;
    Ok(found.is_some())
}

/// `PATCH /api/v1/me/club` payload, all fields optional (JSON Merge Patch,
/// §5.10.5). `Some("")` clears a text field to NULL. `slug` is immutable and
/// not part of the patch (`400 unknown_field` at the API layer).
///
/// Spec: §5.10.5 `ClubPatch`
#[derive(Debug, Clone, Default)]
pub struct ClubPatch {
    pub name: Option<String>,
    /// Plain text, max 500 characters (§5.11.4).
    pub summary: Option<String>,
    /// §5.9.6 slug; `Some("")` clears to NULL (events then fall back to the
    /// default category).
    pub category: Option<String>,
    /// `registered` or `unregistered` (§5.14; registration number and
    /// registry are free text).
    pub legal_form: Option<String>,
    pub register_nr: Option<String>,
    pub register_court: Option<String>,
    /// `https` only (§5.11.1); `Some("")` clears.
    pub website: Option<String>,
    pub address: Option<AddressPatch>,
    pub location: Option<LocationPatch>,
    pub discoverable: Option<bool>,
}

/// `address` part of [`ClubPatch`]; each field optional, `Some("")` clears.
///
/// Spec: §5.10.5 `ClubPatch`, §5.10.5 `Address`
#[derive(Debug, Clone, Default)]
pub struct AddressPatch {
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub locality: Option<String>,
}

/// `location` part of [`ClubPatch`]: `(None, None)` clears the coordinates,
/// `(Some, Some)` sets them; mixed → `incomplete_location`.
///
/// Spec: §5.10.5 `ClubPatch`, §5.10.5 `Location`, §5.11.6
#[derive(Debug, Clone, Default)]
pub struct LocationPatch {
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

/// RFC 3339 UTC now (storage convention §5.3).
fn now_str() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Unix time in milliseconds (for the `Update{Group}` id, §5.4.5).
fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `Some` for a non-empty string, `None` for empty (stored as NULL).
fn non_empty(value: Option<&str>) -> Option<String> {
    value.filter(|s| !s.is_empty()).map(str::to_owned)
}

/// Validates one `ClubPatch` field value; returns the error for the field.
///
/// Spec: §5.10.5, §5.10.6 field codes
fn validate_patch(config: &crate::config::Config, patch: &ClubPatch) -> DomainResult<()> {
    if let Some(name) = &patch.name {
        if name.trim().is_empty() {
            return Err(DomainError::validation("name", "required"));
        }
        if name.chars().count() > MAX_CLUB_NAME {
            return Err(DomainError::validation("name", "too_long"));
        }
    }
    if let Some(summary) = &patch.summary {
        if summary.chars().count() > MAX_CLUB_SUMMARY {
            return Err(DomainError::validation("summary", "too_long"));
        }
    }
    if let Some(category) = &patch.category {
        if !category.is_empty() && Category::from_slug(category).is_none() {
            return Err(DomainError::validation("category", "invalid_choice"));
        }
    }
    if let Some(legal_form) = &patch.legal_form {
        if !legal_form.is_empty() && !matches!(legal_form.as_str(), "registered" | "unregistered") {
            return Err(DomainError::validation("legal_form", "invalid_choice"));
        }
    }
    if let Some(website) = &patch.website {
        if !website.is_empty() {
            let url = url::Url::parse(website)
                .map_err(|_| DomainError::validation("website", "invalid_format"))?;
            if url.scheme() != "https" {
                return Err(DomainError::validation("website", "must_be_https"));
            }
        }
    }
    if let Some(address) = &patch.address {
        if let Some(postal_code) = &address.postal_code {
            if !postal_code.is_empty() {
                // §5.11.6, §5.14: pattern from [instance] when set, else 1–16 chars.
                crate::domain::events::validate_postal_code(config, postal_code)?;
            }
        }
    }
    if let Some(location) = &patch.location {
        validate_coordinates(config, location.lat, location.lon)?;
    }
    Ok(())
}

/// Applies a `ClubPatch` to `club`: validates per §5.10.5, updates the row,
/// sets `updated_at`, and – if any field shown in the Group object (§5.4.1)
/// changed – enqueues `Update{Group}` (id `{actor id}#update-{unix_ms}`,
/// unique per change) with the full Group object to the club followers.
/// Suspended clubs cannot change anything (§5.11.3).
///
/// Spec: §5.10.5 `ClubPatch`, §5.4.1 (profile changes), §5.4.5, §5.6
pub async fn update_club_profile(
    data: &FedData,
    club: &Actor,
    patch: &ClubPatch,
) -> DomainResult<Actor> {
    if club.status == "suspended" {
        return Err(DomainError::Forbidden);
    }
    if club.status != "active" {
        return Err(DomainError::Forbidden); // pending/rejected clubs cannot change (§5.11.5)
    }
    validate_patch(&data.config, patch)?;

    // Merge patch over the current row.
    let name = patch.name.clone().unwrap_or_else(|| club.name.clone());
    let summary = patch
        .summary
        .clone()
        .unwrap_or_else(|| club.summary.clone());
    let category = patch
        .category
        .clone()
        .map(|c| if c.is_empty() { None } else { Some(c) })
        .unwrap_or_else(|| club.category.clone());
    let legal_form = patch
        .legal_form
        .clone()
        .map(|v| non_empty(Some(&v)))
        .unwrap_or_else(|| club.legal_form.clone());
    let register_nr = patch
        .register_nr
        .clone()
        .map(|v| non_empty(Some(&v)))
        .unwrap_or_else(|| club.register_nr.clone());
    let register_court = patch
        .register_court
        .clone()
        .map(|v| non_empty(Some(&v)))
        .unwrap_or_else(|| club.register_court.clone());
    let website = patch
        .website
        .clone()
        .map(|v| non_empty(Some(&v)))
        .unwrap_or_else(|| club.website.clone());
    let street = patch
        .address
        .as_ref()
        .and_then(|a| a.street.clone())
        .map(|v| non_empty(Some(&v)))
        .unwrap_or_else(|| club.street.clone());
    let postal_code = patch
        .address
        .as_ref()
        .and_then(|a| a.postal_code.clone())
        .map(|v| non_empty(Some(&v)))
        .unwrap_or_else(|| club.postal_code.clone());
    let locality = patch
        .address
        .as_ref()
        .and_then(|a| a.locality.clone())
        .map(|v| non_empty(Some(&v)))
        .unwrap_or_else(|| club.locality.clone());
    let (lat, lon) = match &patch.location {
        Some(loc) => validate_coordinates(&data.config, loc.lat, loc.lon)?,
        None => (club.lat, club.lon),
    };
    let discoverable = patch.discoverable.unwrap_or(club.discoverable);

    // Changes of legal_form, register_nr or register_court are recorded in
    // audit_log with the old and new values (§5.10.5, §5.11.5), naming the
    // club's account, so the admin can re-check the register entry. The
    // entry is written after the row update below.
    let register_change: Vec<String> = {
        let mut detail = Vec::new();
        let fmt = |label: &str, old: Option<&str>, new: Option<&str>| {
            format!(
                "{label}: {} -> {}",
                old.unwrap_or("(none)"),
                new.unwrap_or("(none)")
            )
        };
        if legal_form != club.legal_form {
            detail.push(fmt(
                "legal_form",
                club.legal_form.as_deref(),
                legal_form.as_deref(),
            ));
        }
        if register_nr != club.register_nr {
            detail.push(fmt(
                "register_nr",
                club.register_nr.as_deref(),
                register_nr.as_deref(),
            ));
        }
        if register_court != club.register_court {
            detail.push(fmt(
                "register_court",
                club.register_court.as_deref(),
                register_court.as_deref(),
            ));
        }
        detail
    };

    // Fields shown in the Group object (§5.4.1): name, summary, website,
    // address, coordinates, register entry, discoverable. A change of the
    // category alone is local-only (not part of the Group object).
    let group_shown_changed = name != club.name
        || summary != club.summary
        || website != club.website
        || street != club.street
        || postal_code != club.postal_code
        || locality != club.locality
        || lat != club.lat
        || lon != club.lon
        || legal_form != club.legal_form
        || register_nr != club.register_nr
        || register_court != club.register_court
        || discoverable != club.discoverable;

    let now = now_str();
    sqlx::query(
        "UPDATE actor SET name = ?, summary = ?, category = ?, legal_form = ?, register_nr = ?,
            register_court = ?, website = ?, street = ?, postal_code = ?, locality = ?,
            lat = ?, lon = ?, discoverable = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&name)
    .bind(&summary)
    .bind(&category)
    .bind(&legal_form)
    .bind(&register_nr)
    .bind(&register_court)
    .bind(&website)
    .bind(&street)
    .bind(&postal_code)
    .bind(&locality)
    .bind(lat)
    .bind(lon)
    .bind(discoverable)
    .bind(&now)
    .bind(club.id)
    .execute(&data.db)
    .await
    .map_err(DomainError::internal)?;

    let updated = find_actor_by_id(&data.db, club.id)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)?;

    // Audit entry for register-field changes (§5.10.5, §5.11.5), after the
    // row update succeeded.
    if !register_change.is_empty() {
        let account_id: Option<i64> =
            sqlx::query_scalar("SELECT id FROM account WHERE actor_id = ?")
                .bind(club.id)
                .fetch_optional(&data.db)
                .await
                .map_err(DomainError::internal)?;
        crate::db::audit::log(
            &data.db,
            account_id,
            "register change",
            Some(&club.slug),
            &register_change.join("; "),
        )
        .await
        .map_err(DomainError::internal)?;
    }

    if group_shown_changed {
        // Unique id per change: at least the current unix ms, strictly greater
        // than the last `Update{Group}` id of this actor (§5.4.5).
        let mut ms = unix_ms();
        let last: Option<(String,)> = sqlx::query_as(
            "SELECT activity_id FROM delivery_job WHERE actor_id = ? AND activity_id LIKE ? ORDER BY activity_id DESC LIMIT 1",
        )
        .bind(club.id)
        .bind(format!("{}#update-%", club.ap_id))
        .fetch_optional(&data.db)
        .await
        .map_err(DomainError::internal)?;
        if let Some((last_id,)) = last {
            if let Some(suffix) = last_id.strip_prefix(&format!("{}#update-", club.ap_id)) {
                if let Ok(last_ms) = suffix.parse::<u64>() {
                    if ms <= last_ms {
                        ms = last_ms + 1;
                    }
                }
            }
        }
        let group = group_from_actor(&updated, &data.config).map_err(DomainError::internal)?;
        let object = activitypub_federation::protocol::context::WithContext::new(
            group,
            crate::federation::actors::group_context(),
        );
        let object_value =
            serde_json::to_value(&object).map_err(|err| DomainError::internal(err.to_string()))?;
        let update =
            crate::federation::activities::update_group_activity(&updated, ms, &object_value);
        crate::federation::activities::enqueue_activity(data, &updated, &update, &[updated.id])
            .await
            .map_err(DomainError::internal)?;
    }
    Ok(updated)
}

/// The active clubs ordered by `slug` (§5.9.2: only active clubs are
/// visible in public lists).
///
/// Spec: §5.9.2, §5.10.3
pub async fn list_active(data: &FedData) -> DomainResult<Vec<Actor>> {
    sqlx::query_as::<_, Actor>(
        "SELECT * FROM actor WHERE kind = 'group' AND status = 'active' ORDER BY slug ASC",
    )
    .fetch_all(&data.db)
    .await
    .map_err(DomainError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_limit() {
        assert_eq!(MAX_CLUB_NAME, 100);
    }
}

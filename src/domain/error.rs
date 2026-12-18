//! Domain errors with the §5.10.6 codes, so the API layer (slice P7) can map
//! them to HTTP status and `{"error": …, "fields": …}` bodies later.
//!
//! Spec: §5.10.6 Error codes, §5.11.3 (event state table)

/// A domain error. `Validation` carries the field (dotted) and the field code
/// of §5.10.6 (`required`, `too_short`, `too_long`, `invalid_format`,
/// `invalid_choice`, `outside_region`, `end_before_start`, `start_in_past`,
/// `too_long_duration`, `invalid_local_time`, `invalid_timezone`,
/// `incomplete_location`, …).
///
/// Spec: §5.10.6
#[derive(Debug, Clone, thiserror::Error)]
pub enum DomainError {
    /// `422 validation_failed` with `fields[field] = code`.
    #[error("validation failed: {field} = {code}")]
    Validation {
        field: &'static str,
        code: &'static str,
    },
    /// `409 invalid_state` (event/club state table, §5.11.3/§5.11.5).
    #[error("invalid_state")]
    InvalidState,
    /// `404 not_found`.
    #[error("not_found")]
    NotFound,
    /// `410 gone` (deleted object).
    #[error("gone")]
    Gone,
    /// `403 forbidden` (e.g. suspended club cannot change anything, §5.11.3).
    #[error("forbidden")]
    Forbidden,
    /// `429 pending_limit_reached` (at most 50 verified pending clubs,
    /// §5.11.1).
    #[error("pending_limit_reached")]
    PendingLimitReached,
    /// Unexpected internal error (maps to `500` in the API).
    #[error("internal: {0}")]
    Internal(String),
}

/// Result type of the domain layer.
pub type DomainResult<T> = Result<T, DomainError>;

impl DomainError {
    /// `422 validation_failed` for one field.
    ///
    /// Spec: §5.10.6
    pub fn validation(field: &'static str, code: &'static str) -> Self {
        DomainError::Validation { field, code }
    }

    /// Wraps an internal (non-user) error.
    pub fn internal(err: impl std::fmt::Display) -> Self {
        DomainError::Internal(err.to_string())
    }
}

//! Application error type and mapping to HTTP status codes.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

/// Result type of the application.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Application error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found")]
    NotFound,
    #[error("bad request: {0}")]
    BadRequest(String),
    /// Missing or invalid HTTP signature (spec §5.5, AC-09) [Conv].
    #[error("unauthorized")]
    Unauthorized,
    /// `202 Accepted` – duplicate, unknown self-Delete/Update or deleted
    /// actor (spec §5.5.4 steps 3, 6, 7).
    #[error("accepted")]
    Accepted,
    /// `403 Forbidden` – blocked domain (spec §5.5.4 steps 1–2, §5.12).
    #[error("forbidden")]
    Forbidden,
    /// `503 Service Unavailable` – key fetch network error or remote 5xx
    /// (spec §5.5.4 step 5).
    #[error("service unavailable")]
    Unavailable,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    /// A domain-layer error (issue #32: federation handlers call domain
    /// functions and use `?`).
    #[error("{0}")]
    Domain(#[from] crate::domain::error::DomainError),
    #[error(transparent)]
    Federation(#[from] activitypub_federation::error::Error),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl Error {
    /// HTTP status for this error.
    pub fn status(&self) -> StatusCode {
        match self {
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::BadRequest(_) => StatusCode::BAD_REQUEST,
            Error::Unauthorized => StatusCode::UNAUTHORIZED,
            Error::Accepted => StatusCode::ACCEPTED,
            Error::Forbidden => StatusCode::FORBIDDEN,
            Error::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Error::Database(_) | Error::Domain(_) | Error::Federation(_) | Error::Internal(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = self.status();
        if status.is_server_error() {
            tracing::error!(error = %self, "internal error");
            return (status, "internal error").into_response();
        }
        (status, self.to_string()).into_response()
    }
}

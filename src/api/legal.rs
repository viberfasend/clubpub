//! Legal texts: `GET /api/v1/terms` serves `{version, text}` from
//! `[legal] terms_path` (§5.13); `GET /api/v1/instance` returns the operator
//! data and the self-declaration (`[legal] declaration_path`, else the
//! built-in locale text, §5.11.1). Versions are the first 12 hex digits of
//! the SHA-256 of the file.
//!
//! Spec: §5.10.3, §5.13, §5.11.1, §5.7.2

use crate::api::public::{builtin_declaration, Declaration};
use crate::api::{ApiError, ApiResult};
use crate::config::Config;
use crate::federation::FedData;
use axum::Json;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Version of a text: first 12 hex digits of its SHA-256 (§5.13).
///
/// Spec: §5.13
pub fn version_of(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// Loads the terms of use (`[legal] terms_path`, relative to `data_dir`);
/// `None` when not configured. Returns `(version, text)`.
///
/// Spec: §5.13, §5.7.2
pub fn load_terms(config: &Config) -> ApiResult<Option<(String, String)>> {
    let Some(path) = config.terms_path() else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path).map_err(|err| {
        tracing::error!(path = %path.display(), %err, "cannot read terms file");
        ApiError::Internal
    })?;
    Ok(Some((version_of(&text), text)))
}

/// The self-declaration `{version, text}`: the `[legal] declaration_path`
/// file when set, else the built-in text of the instance locale (§5.11.1).
///
/// Spec: §5.11.1, §5.13, §5.7.2
pub fn declaration(config: &Config) -> Declaration {
    if let Some(path) = config.declaration_path() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            return Declaration {
                version: version_of(&text),
                text,
            };
        }
        tracing::warn!(path = %path.display(), "cannot read declaration file, using built-in text");
    }
    builtin_declaration(config.locale())
}

/// The `legal` object of `GET /api/v1/instance`: operator data from
/// `[legal]` plus the terms version (§5.10.3, §5.13).
///
/// Spec: §5.10.3, §5.13
pub fn legal_public(config: &Config) -> Option<serde_json::Value> {
    let legal = config.legal.as_ref()?;
    let terms_version = load_terms(config).ok().flatten().map(|(v, _)| v);
    Some(serde_json::json!({
        "operator_name": legal.operator_name,
        "operator_address": legal.operator_address,
        "operator_email": legal.operator_email,
        "operator_representative": legal.operator_representative,
        "terms_version": terms_version,
    }))
}

/// `GET /api/v1/terms` – `{version, text}` of the terms of use (§5.13);
/// `404` when no `[legal] terms_path` is configured.
///
/// Spec: §5.10.3, §5.13
#[utoipa::path(
    get,
    path = "/api/v1/terms",
    responses((status = 200, body = Declaration), (status = 404, description = "no terms configured", body = serde_json::Value))
)]
pub async fn terms(data: FedData) -> ApiResult<Json<Declaration>> {
    let (version, text) = load_terms(&data.config)?.ok_or(ApiError::NotFound)?;
    Ok(Json(Declaration { version, text }))
}

/// `LegalPublic` for the OpenAPI document (§5.10.3).
///
/// Spec: §5.10.3
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct LegalPublic {
    pub operator_name: String,
    pub operator_address: String,
    pub operator_email: String,
    pub operator_representative: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terms_version: Option<String>,
}

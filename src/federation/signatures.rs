//! HTTP Signatures per draft-cavage-http-signatures-12 [Conv]:
//! RSASSA-PKCS1-v1_5 with SHA-256, `Digest: SHA-256=…` over the body.
//!
//! The federation library keeps its own implementation private
//! (`http_signatures::verify_signature` is `pub(crate)`), so ClubPub
//! implements the verification itself (spec §5.5.4 step 4) and signs
//! outgoing deliveries (§5.6) with the same signing-string format the library
//! verifies: `(request-target)`, then the listed headers, joined with `\n`.
//!
//! Spec: §5.5.4 step 4 (receive), §5.6 (delivery signing)

use crate::error::Error;
use axum::http::{HeaderMap, Method, Uri};
use base64::engine::general_purpose::STANDARD as Base64;
use base64::Engine;
use rsa::pkcs1v15::VerifyingKey;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::signature::Verifier;
use rsa::{Pkcs1v15Sign, PrivateKey, PublicKey};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::Duration;
use url::Url;

/// Clock-skew window for `Date`/`(created)`: at most 1 h past and 1 h future
/// [Conv: Mastodon] (spec §5.5.4 step 4).
pub const MAX_CLOCK_SKEW: Duration = Duration::from_secs(60 * 60);

/// Parsed parameters of a `Signature` (or `Authorization: Signature …`)
/// header [Conv].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureParams {
    pub key_id: String,
    pub algorithm: Option<String>,
    pub headers: Vec<String>,
    pub signature: String,
    pub created: Option<u64>,
    pub expires: Option<u64>,
}

/// Errors of the signature pre-checks and verification (spec §5.5.4 step 4) –
/// every one of them maps to `401`.
///
/// Spec: §5.5.4 step 4 (AC-09)
#[derive(Debug, thiserror::Error)]
pub enum SignatureError {
    #[error("missing Signature header")]
    Missing,
    #[error("malformed Signature header: {0}")]
    Malformed(String),
    #[error("unsupported algorithm {0:?} (allowed: absent, rsa-sha256, hs2019)")]
    Algorithm(String),
    #[error("signed header list {0:?} misses a required header")]
    Headers(Vec<String>),
    #[error("keyId host {key_id_host} differs from actor host {actor_host}")]
    KeyIdHost {
        key_id_host: String,
        actor_host: String,
    },
    #[error("date/created missing or unparseable")]
    DateMissing,
    #[error("date/created outside the ±1 h window")]
    DateSkew,
    #[error("(expires) is exceeded")]
    Expired,
    #[error("digest missing or not SHA-256")]
    DigestAlgorithm,
    #[error("digest does not match the body")]
    DigestMismatch,
    #[error("invalid signature")]
    Invalid,
}

/// Extracts the `Signature` header value: either the `Signature` header or
/// `Authorization: Signature …` [Conv].
///
/// Spec: §5.5.4 step 4
pub fn signature_header_value(headers: &HeaderMap) -> Option<&str> {
    if let Some(value) = headers.get("signature").and_then(|v| v.to_str().ok()) {
        return Some(value);
    }
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Signature "))
}

/// Parses a `Signature` header value into its parameters (comma-separated
/// `key="value"` pairs) [Conv].
///
/// Spec: §5.5.4 step 4
pub fn parse_signature_header(value: &str) -> Result<SignatureParams, SignatureError> {
    let mut key_id = None;
    let mut algorithm = None;
    let mut headers = None;
    let mut signature = None;
    let mut created = None;
    let mut expires = None;
    for part in value.split(',') {
        let part = part.trim();
        let Some((key, val)) = part.split_once('=') else {
            return Err(SignatureError::Malformed(part.to_owned()));
        };
        let val = val.trim().trim_matches('"');
        match key.trim() {
            "keyId" => key_id = Some(val.to_owned()),
            "algorithm" => algorithm = Some(val.to_owned()),
            "headers" => headers = Some(val.split_whitespace().map(|h| h.to_lowercase()).collect()),
            "signature" => signature = Some(val.to_owned()),
            "created" => {
                created = Some(
                    val.parse::<u64>()
                        .map_err(|_| SignatureError::Malformed(part.to_owned()))?,
                )
            }
            "expires" => {
                expires = Some(
                    val.parse::<u64>()
                        .map_err(|_| SignatureError::Malformed(part.to_owned()))?,
                )
            }
            _ => {} // unknown parameters are ignored (draft-cavage)
        }
    }
    Ok(SignatureParams {
        key_id: key_id.ok_or_else(|| SignatureError::Malformed("no keyId".to_owned()))?,
        algorithm,
        headers: headers.ok_or_else(|| SignatureError::Malformed("no headers".to_owned()))?,
        signature: signature.ok_or_else(|| SignatureError::Malformed("no signature".to_owned()))?,
        created,
        expires,
    })
}

/// Host of a URL (lowercased, without port) – `None` for IP literals.
///
/// Spec: §5.5.4 step 4 (host comparison)
pub fn url_host(url: &Url) -> Option<String> {
    url.domain().map(|d| d.to_lowercase())
}

/// Runs the header pre-checks of spec §5.5.4 step 4 that need no key:
/// algorithm, signed header list, `keyId` host = `actor` host, `Date`/`(created)`
/// parse and ±1 h window, `(expires)`, and `Digest: SHA-256` over the body.
///
/// Spec: §5.5.4 step 4 [Conv] (AC-09)
pub fn precheck_signature(
    headers: &HeaderMap,
    body: &[u8],
    actor_host: &str,
    now_unix: u64,
) -> Result<SignatureParams, SignatureError> {
    let value = signature_header_value(headers).ok_or(SignatureError::Missing)?;
    let params = parse_signature_header(value)?;

    // Algorithm: absent, rsa-sha256 or hs2019; verification is always
    // RSASSA-PKCS1-v1_5 with SHA-256.
    if let Some(alg) = &params.algorithm {
        if !matches!(alg.as_str(), "rsa-sha256" | "hs2019") {
            return Err(SignatureError::Algorithm(alg.clone()));
        }
    }

    // The signed header list must contain (request-target), host, digest and
    // date or (created).
    let list = &params.headers;
    let has = |h: &str| list.iter().any(|x| x == h);
    if !has("(request-target)") || !has("host") || !has("digest") {
        return Err(SignatureError::Headers(list.clone()));
    }
    if !has("date") && !has("(created)") {
        return Err(SignatureError::Headers(list.clone()));
    }

    // keyId host = actor host.
    let key_id_url = Url::parse(&params.key_id).map_err(|_| SignatureError::KeyIdHost {
        key_id_host: params.key_id.clone(),
        actor_host: actor_host.to_owned(),
    })?;
    if url_host(&key_id_url).as_deref() != Some(actor_host) {
        return Err(SignatureError::KeyIdHost {
            key_id_host: url_host(&key_id_url).unwrap_or_default(),
            actor_host: actor_host.to_owned(),
        });
    }

    // Date/(created) window and (expires).
    if let Some(created) = params.created {
        let skew = now_unix.abs_diff(created);
        if skew > MAX_CLOCK_SKEW.as_secs() {
            return Err(SignatureError::DateSkew);
        }
    } else {
        let date = headers
            .get(axum::http::header::DATE)
            .and_then(|v| v.to_str().ok())
            .ok_or(SignatureError::DateMissing)?;
        let parsed = httpdate::parse_http_date(date).map_err(|_| SignatureError::DateMissing)?;
        let unix = parsed
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| SignatureError::DateMissing)?
            .as_secs();
        if now_unix.abs_diff(unix) > MAX_CLOCK_SKEW.as_secs() {
            return Err(SignatureError::DateSkew);
        }
    }
    if let Some(expires) = params.expires {
        if expires <= now_unix {
            return Err(SignatureError::Expired);
        }
    }

    // Digest: SHA-256=<base64> matching the body.
    let digest_header = headers
        .get("digest")
        .and_then(|v| v.to_str().ok())
        .ok_or(SignatureError::DigestAlgorithm)?;
    let expected = Base64.encode(Sha256::digest(body));
    let mut matched = false;
    for part in digest_header.split(',') {
        let part = part.trim();
        if let Some((alg, val)) = part.split_once('=') {
            if alg.trim().eq_ignore_ascii_case("SHA-256") && val.trim() == expected {
                matched = true;
            }
        }
    }
    if !matched {
        // A Digest header with only other algorithms is a 401 as well
        // (the signed `digest` header would not verify).
        if !digest_header.contains("SHA-256") {
            return Err(SignatureError::DigestAlgorithm);
        }
        return Err(SignatureError::DigestMismatch);
    }

    Ok(params)
}

/// Builds the signing string for the given signed header list, exactly as the
/// library's verifier does: `(request-target): {method} {path}` plus one
/// `{header}: {value}` line per listed header, joined with `\n` [Conv].
///
/// Spec: §5.5.4 step 4
pub fn build_signing_string(
    method: &Method,
    uri: &Uri,
    signed_headers: &[String],
    headers: &HeaderMap,
    params: &SignatureParams,
) -> Result<String, SignatureError> {
    // Case-insensitive header lookup.
    let map: BTreeMap<String, String> = headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|v| (name.as_str().to_lowercase(), v.to_owned()))
        })
        .collect();
    let path_and_query = uri.path_and_query().map(|p| p.as_str()).unwrap_or("");
    let request_target = format!("{} {}", method.as_str().to_lowercase(), path_and_query);

    let mut lines = Vec::new();
    for h in signed_headers {
        let line = match h.as_str() {
            "(request-target)" => format!("(request-target): {request_target}"),
            "(created)" => match params.created {
                Some(c) => format!("(created): {c}"),
                None => return Err(SignatureError::Headers(signed_headers.to_vec())),
            },
            "(expires)" => match params.expires {
                Some(e) => format!("(expires): {e}"),
                None => return Err(SignatureError::Headers(signed_headers.to_vec())),
            },
            other => match map.get(other) {
                Some(v) => format!("{other}: {v}"),
                None => return Err(SignatureError::Headers(signed_headers.to_vec())),
            },
        };
        lines.push(line);
    }
    Ok(lines.join("\n"))
}

/// Verifies the RSA signature over the signing string
/// (RSASSA-PKCS1-v1_5, SHA-256) [Conv].
///
/// Spec: §5.5.4 step 4
pub fn verify_signature(
    headers: &HeaderMap,
    method: &Method,
    uri: &Uri,
    params: &SignatureParams,
    public_key_pem: &str,
) -> Result<(), SignatureError> {
    let signing_string = build_signing_string(method, uri, &params.headers, headers, params)?;
    let public_key =
        PublicKey::from_public_key_pem(public_key_pem).map_err(|_| SignatureError::Invalid)?;
    let signature = Base64
        .decode(params.signature.trim())
        .map_err(|_| SignatureError::Invalid)?;
    let verifying_key = VerifyingKey::<Sha256>::new(public_key);
    let sig = rsa::pkcs1v15::Signature::try_from(signature.as_slice())
        .map_err(|_| SignatureError::Invalid)?;
    verifying_key
        .verify(signing_string.as_bytes(), &sig)
        .map_err(|_| SignatureError::Invalid)?;
    Ok(())
}

/// Signs a request body for an outgoing delivery: returns the `Signature`
/// header value. The signed headers are `(request-target) host date digest`
/// (Mastodon-compatible, matching `http_signature_compat(true)`) [Conv].
///
/// Spec: §5.6 Delivery (signing), §5.5.4 coverage table
pub fn sign_outgoing(
    method: &Method,
    path_and_query: &str,
    host: &str,
    body: &[u8],
    private_key_pem: &str,
    key_id: &str,
    // The `Date` header value of the request (must be the value that is
    // actually sent, so signature and header cannot diverge).
    date: &str,
) -> Result<String, Error> {
    let private_key = PrivateKey::from_pkcs8_pem(private_key_pem)
        .map_err(|err| Error::Internal(anyhow::anyhow!("parse private key: {err}")))?;
    let digest = Base64.encode(Sha256::digest(body));
    let signing_string = format!(
        "(request-target): {} {}\nhost: {}\ndate: {}\ndigest: SHA-256={}",
        method.as_str().to_lowercase(),
        path_and_query,
        host,
        date,
        digest
    );
    let signature = private_key
        .sign(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(signing_string.as_bytes()),
        )
        .map_err(|err| Error::Internal(anyhow::anyhow!("rsa sign: {err}")))?;
    Ok(format!(
        "keyId=\"{key_id}\",algorithm=\"rsa-sha256\",headers=\"(request-target) host date digest\",signature=\"{}\"",
        Base64.encode(&signature)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    /// A fixed test key pair (generated once with the library).
    fn test_keys() -> (String, String) {
        let keypair =
            activitypub_federation::http_signatures::generate_actor_keypair().expect("keypair");
        (keypair.private_key, keypair.public_key)
    }

    fn signed_request(
        private_key: &str,
        key_id: &str,
        path: &str,
        host: &str,
        body: &[u8],
    ) -> (HeaderMap, SignatureParams) {
        let mut headers = HeaderMap::new();
        let digest = Base64.encode(Sha256::digest(body));
        let date = httpdate::fmt_http_date(std::time::SystemTime::now());
        let signing_string = format!(
            "(request-target): post {path}\nhost: {host}\ndate: {date}\ndigest: SHA-256={digest}"
        );
        let key = PrivateKey::from_pkcs8_pem(private_key).expect("parse key");
        let sig = key
            .sign(
                Pkcs1v15Sign::new::<Sha256>(),
                &Sha256::digest(signing_string.as_bytes()),
            )
            .expect("sign");
        let header = format!(
            "keyId=\"{key_id}\",algorithm=\"rsa-sha256\",headers=\"(request-target) host date digest\",signature=\"{}\"",
            Base64.encode(sig)
        );
        headers.insert("signature", HeaderValue::from_str(&header).unwrap());
        headers.insert("host", HeaderValue::from_str(host).unwrap());
        headers.insert(
            axum::http::header::DATE,
            HeaderValue::from_str(&date).unwrap(),
        );
        headers.insert(
            "digest",
            HeaderValue::from_str(&format!("SHA-256={digest}")).unwrap(),
        );
        let params = parse_signature_header(&header).unwrap();
        (headers, params)
    }

    #[test]
    fn sign_and_verify_roundtrip() {
        let (private_key, public_key) = test_keys();
        let body = br#"{"type":"Follow"}"#;
        let (headers, params) = signed_request(
            &private_key,
            "https://remote.example/users/alice#main-key",
            "/inbox",
            "vereine.example",
            body,
        );
        let method = Method::POST;
        let uri: Uri = "/inbox".parse().unwrap();
        verify_signature(&headers, &method, &uri, &params, &public_key).unwrap();
        // Wrong body → digest mismatch in precheck, and signature over
        // different content fails.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(matches!(
            precheck_signature(&headers, b"other", "remote.example", now),
            Err(SignatureError::DigestMismatch)
        ));
        assert!(verify_signature(&headers, &method, &uri, &params, &public_key).is_ok());
        let tampered = SignatureParams {
            signature: Base64.encode([0u8; 256]),
            ..params.clone()
        };
        assert!(matches!(
            verify_signature(&headers, &method, &uri, &tampered, &public_key),
            Err(SignatureError::Invalid)
        ));
    }

    #[test]
    fn precheck_rejects_bad_algorithm_and_skew() {
        let (private_key, _public) = test_keys();
        let body = b"{}";
        let (mut headers, _params) = signed_request(
            &private_key,
            "https://remote.example/u/alice#main-key",
            "/inbox",
            "vereine.example",
            body,
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        // algorithm="ed25519" in the header itself → rejected.
        let bad_alg = headers
            .get("signature")
            .unwrap()
            .to_str()
            .unwrap()
            .replace("rsa-sha256", "ed25519");
        headers.insert("signature", HeaderValue::from_str(&bad_alg).unwrap());
        assert!(matches!(
            precheck_signature(&headers, body, "remote.example", now),
            Err(SignatureError::Algorithm(_))
        ));
        headers.insert(
            "signature",
            HeaderValue::from_str(&bad_alg.replace("ed25519", "rsa-sha256")).unwrap(),
        );
        // Date 2 h in the past → skew.
        let old = httpdate::fmt_http_date(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(now - 7200),
        );
        headers.insert(
            axum::http::header::DATE,
            HeaderValue::from_str(&old).unwrap(),
        );
        assert!(matches!(
            precheck_signature(&headers, body, "remote.example", now),
            Err(SignatureError::DateSkew)
        ));
        // keyId host ≠ actor host.
        let (headers, _p) = signed_request(
            &private_key,
            "https://other.example/u/alice#main-key",
            "/inbox",
            "vereine.example",
            body,
        );
        assert!(matches!(
            precheck_signature(&headers, body, "remote.example", now),
            Err(SignatureError::KeyIdHost { .. })
        ));
    }

    #[test]
    fn sign_outgoing_matches_library_format() {
        let (private_key, _public) = test_keys();
        let date = httpdate::fmt_http_date(std::time::SystemTime::now());
        let header = sign_outgoing(
            &Method::POST,
            "/inbox",
            "remote.example",
            b"{}",
            &private_key,
            "https://vereine.example/relay#main-key",
            &date,
        )
        .unwrap();
        let params = parse_signature_header(&header).unwrap();
        assert_eq!(
            params.headers,
            ["(request-target)", "host", "date", "digest"]
        );
        assert_eq!(params.algorithm.as_deref(), Some("rsa-sha256"));
        assert_eq!(params.key_id, "https://vereine.example/relay#main-key");
    }
}

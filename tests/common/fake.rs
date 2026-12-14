//! A fake remote ActivityPub server for tests: serves a `Person` actor with
//! a real test key pair and records every POST it receives (headers + body).
//!
//! The server is bound to `127.0.0.1:0` but addressed as
//! `http://localhost:{port}`: the federation library rejects IP-literal hosts
//! (`Url::domain()` is `None` for them) even in debug mode, while `localhost`
//! is a plain hostname and allowed with `debug = true` (§5.12).
//!
//! The signing helper implements draft-cavage-http-signatures-12 the way
//! Mastodon sends it: `(request-target) host date digest`, rsa-sha256,
//! `Digest: SHA-256=…` [Conv].

use activitypub_federation::http_signatures::{generate_actor_keypair, Keypair};
use axum::extract::State;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::Router;
use base64::engine::general_purpose::STANDARD as Base64;
use base64::Engine;
use rsa::pkcs8::DecodePrivateKey;
use rsa::{Pkcs1v15Sign, RsaPrivateKey};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use url::Url;

/// One POST received by the fake server.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub uri: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

/// A running fake remote instance (actor `alice`).
pub struct FakeRemote {
    /// `http://localhost:{port}` – use this in actor ids and inbox URLs.
    pub base_url: String,
    /// `{base_url}/users/alice`
    pub actor_id: String,
    /// `{base_url}/inbox` (personal inbox of alice)
    pub inbox_url: String,
    /// `{base_url}/shared` (shared inbox)
    pub shared_inbox_url: String,
    /// Test key pair of alice; `public_key` goes into the actor JSON.
    pub keypair: Keypair,
    /// All POSTs received so far, in arrival order.
    pub received: Arc<Mutex<Vec<RecordedRequest>>>,
    /// `{base_url}/flaky` – records every POST and answers with
    /// [`FakeRemote::set_flaky_status`] (default `500`).
    pub flaky_url: String,
    flaky_status: Arc<AtomicU16>,
    _shutdown: tokio::task::JoinHandle<()>,
}

/// Starts the fake server on `127.0.0.1:0` and returns its handle.
///
/// Spec: §5.8 (AC-01, AC-09, AC-14 replace Mastodon/Mobilizon with a local
/// fake server)
pub async fn start() -> FakeRemote {
    let keypair = generate_actor_keypair().expect("generate test keypair");
    let received: Arc<Mutex<Vec<RecordedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let flaky_status = Arc::new(AtomicU16::new(500));
    let state = FakeState {
        received: received.clone(),
        keypair: keypair.clone(),
        flaky_status: flaky_status.clone(),
    };
    let app = Router::new()
        .route("/users/alice", get(actor))
        .route("/inbox", post(record))
        .route("/users/alice/inbox", post(record))
        // Delivery classification tests: answer with the given status code
        // (429 also sends `Retry-After: 120`).
        .route("/fail/:code", post(fail))
        // Host health tests: switchable answer (§5.6).
        .route("/flaky", post(flaky))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind fake server");
    let port = listener.local_addr().expect("local addr").port();
    // `localhost`, not `127.0.0.1`: see module docs (IP literals are rejected).
    let base_url = format!("http://localhost:{port}");
    let actor_id = format!("{base_url}/users/alice");
    let inbox_url = format!("{base_url}/users/alice/inbox");
    let shared_inbox_url = format!("{base_url}/inbox");
    let flaky_url = format!("{base_url}/flaky");
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve fake server");
    });
    FakeRemote {
        base_url,
        actor_id,
        inbox_url,
        shared_inbox_url,
        keypair,
        received,
        flaky_url,
        flaky_status,
        _shutdown: handle,
    }
}

impl FakeRemote {
    /// Sets the status code `POST /flaky` answers with.
    pub fn set_flaky_status(&self, status: u16) {
        self.flaky_status.store(status, Ordering::SeqCst);
    }

    /// Number of POSTs received so far.
    pub fn received_count(&self) -> usize {
        self.received.lock().expect("lock received").len()
    }
}

/// `POST /flaky` – records the request and answers with the switchable
/// status code.
async fn flaky(State(state): State<FakeState>, req: Request<axum::body::Body>) -> StatusCode {
    let status = state.flaky_status.load(Ordering::SeqCst);
    let _ = record(State(state), req).await;
    StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

/// `POST /fail/:code` – answers with the status code from the path.
async fn fail(
    axum::extract::Path(code): axum::extract::Path<u16>,
    req: Request<axum::body::Body>,
) -> impl IntoResponse {
    let (parts, body) = req.into_parts();
    let _ = axum::body::to_bytes(body, 1024 * 1024).await;
    let mut response = StatusCode::from_u16(code)
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
        .into_response();
    if code == 429 {
        response
            .headers_mut()
            .insert("retry-after", "120".parse().unwrap());
    }
    let _ = parts;
    response
}

#[derive(Clone)]
struct FakeState {
    received: Arc<Mutex<Vec<RecordedRequest>>>,
    keypair: Keypair,
    flaky_status: Arc<AtomicU16>,
}

/// `GET /users/alice` – the remote actor as `application/activity+json` [Spec].
async fn actor(
    State(state): State<FakeState>,
    req: Request<axum::body::Body>,
) -> impl IntoResponse {
    let base = format!(
        "{}://{}",
        req.uri().scheme_str().unwrap_or("http"),
        req.headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("localhost")
    );
    let actor = serde_json::json!({
        "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
        "id": format!("{base}/users/alice"),
        "type": "Person",
        "preferredUsername": "alice",
        "name": "Alice Test",
        "inbox": format!("{base}/users/alice/inbox"),
        "endpoints": { "sharedInbox": format!("{base}/inbox") },
        "publicKey": {
            "id": format!("{base}/users/alice#main-key"),
            "owner": format!("{base}/users/alice"),
            "publicKeyPem": state.keypair.public_key,
        },
        "url": format!("{base}/users/alice"),
    });
    let mut response = serde_json::to_string(&actor)
        .expect("serialize actor")
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/activity+json".parse().expect("content type"),
    );
    response
}

/// `POST /inbox`, `/users/alice/inbox` – record the request, answer 202.
async fn record(
    State(state): State<FakeState>,
    req: Request<axum::body::Body>,
) -> Result<StatusCode, StatusCode> {
    let (parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, 1024 * 1024)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    state
        .received
        .lock()
        .expect("lock received")
        .push(RecordedRequest {
            method: parts.method.to_string(),
            uri: parts.uri.to_string(),
            headers: parts.headers.clone(),
            body: bytes.to_vec(),
        });
    Ok(StatusCode::ACCEPTED)
}

/// Builds a signed `POST` to `path` on `host` with the given body, per
/// draft-cavage-http-signatures-12 [Conv]: signed headers
/// `(request-target) host date digest`, algorithm rsa-sha256, plus
/// `Digest: SHA-256=…` over the body. This is the shape Mastodon sends.
///
/// Spec: §5.5.4 step 4, §5.8 AC-09/AC-14
pub fn signed_post(
    path: &str,
    host: &str,
    body: &[u8],
    private_key_pem: &str,
    key_id: &str,
) -> Request<axum::body::Body> {
    signed_post_with_date(
        path,
        host,
        body,
        private_key_pem,
        key_id,
        std::time::SystemTime::now(),
    )
}

/// Same as [`signed_post`], but with an explicit `Date` header (for clock
/// skew tests, spec §5.5.4 step 4).
pub fn signed_post_with_date(
    path: &str,
    host: &str,
    body: &[u8],
    private_key_pem: &str,
    key_id: &str,
    date_time: std::time::SystemTime,
) -> Request<axum::body::Body> {
    let private_key = RsaPrivateKey::from_pkcs8_pem(private_key_pem).expect("parse test key");
    let digest = Base64.encode(Sha256::digest(body));
    let date = httpdate::fmt_http_date(date_time);
    // The signing string is built exactly like the library verifies it:
    // `(request-target): post /path\nhost: …\ndate: …\ndigest: SHA-256=…`.
    let signing_string = format!(
        "(request-target): post {path}\nhost: {host}\ndate: {date}\ndigest: SHA-256={digest}"
    );
    let signature = private_key
        .sign(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(signing_string.as_bytes()),
        )
        .expect("sign");
    let signature_b64 = Base64.encode(signature);
    let signature_header = format!(
        "keyId=\"{key_id}\",algorithm=\"rsa-sha256\",headers=\"(request-target) host date digest\",signature=\"{signature_b64}\""
    );
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/activity+json")
        .header(header::HOST, host)
        .header(header::DATE, &date)
        .header("digest", format!("SHA-256={digest}"))
        .header("signature", signature_header)
        .body(axum::body::Body::from(body.to_vec()))
        .expect("build request")
}

/// Sends a request built with [`signed_post`] to the fake server over real
/// HTTP (via reqwest), preserving method, URI, headers and body. `base_url`
/// is the fake's base URL (the signed request URI is only a path).
pub async fn send(signed: Request<axum::body::Body>, base_url: &str) -> reqwest::Response {
    let client = reqwest::Client::new();
    let (parts, body) = signed.into_parts();
    let bytes = axum::body::to_bytes(body, 1024 * 1024)
        .await
        .expect("read body");
    // The request URI is a path; send it to the fake server's address.
    let url = Url::parse(base_url)
        .expect("base")
        .join(&parts.uri.to_string())
        .expect("join url");
    let mut req = client.request(parts.method, url);
    for (name, value) in &parts.headers {
        req = req.header(name.as_str(), value.as_bytes());
    }
    req.body(bytes.to_vec()).send().await.expect("send request")
}

/// Parses an actor URL into `(host with port, path with query)` for signing.
pub fn split_url(url: &str) -> (String, String) {
    let url = Url::parse(url).expect("parse url");
    let host = match url.port() {
        Some(port) => format!("{}:{}", url.host_str().expect("host"), port),
        None => url.host_str().expect("host").to_owned(),
    };
    let path = url.path().to_owned();
    let path = match url.query() {
        Some(q) => format!("{path}?{q}"),
        None => path,
    };
    (host, path)
}

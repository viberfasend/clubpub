//! Shared helpers for integration tests.
#![allow(dead_code)]

pub mod fake;

use activitypub_federation::config::FederationConfig;
use activitypub_federation::http_signatures::Keypair;
use axum::body::Body;
use axum::http::{header, Request, Response};
use axum::Router;
use clubpub::db::actors::{insert_club, NewClub};
use clubpub::{AppState, Config};
use http_body_util::BodyExt;
use tempfile::TempDir;
use tower::ServiceExt;

pub const DOMAIN: &str = "vereine.example";

/// Placeholder key pair for tests (RSA key generation is slow in debug mode;
/// `federation::actors::generate_keypair` is covered by its own unit test).
pub fn test_keypair() -> Keypair {
    Keypair {
        private_key: "PRIVATE".to_owned(),
        public_key: "PUBLIC".to_owned(),
    }
}

/// Test instance with its own SQLite file in a temporary directory.
pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    /// Federation configuration; tests spawn the background workers with it.
    pub federation: FederationConfig<AppState>,
    _dir: TempDir,
}

/// Base configuration of a test instance (domain `vereine.example`).
///
/// The core is region- and language-neutral (§5.14): tests that need a
/// region or a language configure them explicitly – this base config sets
/// the German pilot values (as commented in `config.example.toml`), so most
/// tests keep their expectations.
pub fn base_config(data_dir: impl Into<std::path::PathBuf>) -> Config {
    Config {
        domain: DOMAIN.to_owned(),
        listen: "127.0.0.1:0".parse().unwrap(),
        data_dir: data_dir.into(),
        admin_email: "admin@vereine.example".to_owned(),
        debug: false,
        instance: pilot_instance_config(),
        web: pilot_web_config(),
        smtp: None,
        limits: Default::default(),
        backup: Default::default(),
        legal: None,
        feeds: Default::default(),
    }
}

/// `[instance]` of the German pilot, set explicitly in tests (§5.14).
pub fn pilot_instance_config() -> clubpub::config::InstanceConfig {
    clubpub::config::InstanceConfig {
        name: "Vereine im Saarland".to_owned(),
        description: String::new(),
        language: clubpub::locale::Locale::De,
        timezone: "Europe/Berlin".to_owned(),
        registration_open: true,
        region: Some("Saarland".to_owned()),
        country: Some("DE".to_owned()),
        bbox: Some([6.35, 49.1, 7.41, 49.64]),
        postal_code_pattern: Some("^[0-9]{5}$".to_owned()),
    }
}

/// `[web]` paths of the German pilot UI, set explicitly in tests (§5.14).
pub fn pilot_web_config() -> clubpub::config::WebConfig {
    clubpub::config::WebConfig {
        base_url: String::new(),
        club: "/verein/{slug}".to_owned(),
        event: "/termin/{uuid}".to_owned(),
        note: "/mitteilung/{uuid}".to_owned(),
        verify_email: "/registrieren/bestaetigen?token={token}".to_owned(),
        reset_password: "/passwort-zuruecksetzen?token={token}".to_owned(),
        login: "/anmelden".to_owned(),
        forgot_password: "/passwort-vergessen".to_owned(),
        admin_club: "/admin/vereine/{id}".to_owned(),
        admin_reports: "/admin/meldungen".to_owned(),
        feed_source: "/club/feeds/{id}".to_owned(),
        feed_review: "/club/feed-items".to_owned(),
    }
}

/// Neutral test configuration (the §5.14 defaults: `en`, `UTC`, no region).
pub fn neutral_config(data_dir: impl Into<std::path::PathBuf>) -> Config {
    Config {
        domain: DOMAIN.to_owned(),
        listen: "127.0.0.1:0".parse().unwrap(),
        data_dir: data_dir.into(),
        admin_email: "admin@vereine.example".to_owned(),
        debug: false,
        instance: Default::default(),
        web: Default::default(),
        smtp: None,
        limits: Default::default(),
        backup: Default::default(),
        legal: None,
        feeds: Default::default(),
    }
}

/// Base configuration with `debug = true`: `http://` base URLs and
/// `localhost` fetch targets are allowed (§5.12). Needed by tests that talk
/// to the fake remote server (item: receive pipeline, AC-01/AC-09/AC-14).
pub fn debug_config(data_dir: impl Into<std::path::PathBuf>) -> Config {
    let mut config = base_config(data_dir);
    config.debug = true;
    config
}

pub async fn app() -> TestApp {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = base_config(dir.path());
    build_app(config, dir).await
}

/// Test app with `debug = true` (http base URL, localhost fetches allowed).
pub async fn debug_app() -> TestApp {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = debug_config(dir.path());
    build_app(config, dir).await
}

/// Test app with a custom configuration (the database lives in
/// `config.data_dir`; a fresh temp dir is kept alive for the app).
pub async fn app_with_config(config: Config) -> TestApp {
    let dir = tempfile::tempdir().expect("tempdir");
    build_app(config, dir).await
}

async fn build_app(config: Config, dir: TempDir) -> TestApp {
    let app = clubpub::build(config).await.expect("build app");
    let state = app.federation.to_request_data().app_data().clone();
    TestApp {
        router: app.router,
        state,
        federation: app.federation,
        _dir: dir,
    }
}

impl TestApp {
    pub async fn request(&self, request: Request<Body>) -> Response<Body> {
        self.router.clone().oneshot(request).await.expect("request")
    }

    pub async fn get(&self, uri: &str) -> Response<Body> {
        self.request(Request::get(uri).body(Body::empty()).unwrap())
            .await
    }

    /// Inserts a club via `db::actors::insert_club` with test defaults
    /// (category `sport`, coordinates 49.23/7.0, placeholder keys).
    pub async fn insert_club(&self, slug: &str, name: &str, status: &str) -> i64 {
        let keys = test_keypair();
        let club = NewClub {
            slug,
            name,
            status,
            summary: None,
            category: Some("sports"),
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: None,
            postal_code: None,
            locality: None,
            lat: Some(49.23),
            lon: Some(7.0),
            keys: &keys,
        };
        self.insert_club_full(&club).await
    }

    /// Inserts a club with a freshly generated real RSA key pair (needed
    /// when the delivery worker must sign with the club's key, e.g. AC-01).
    pub async fn insert_club_real_keys(&self, slug: &str, name: &str, status: &str) -> i64 {
        let keys = activitypub_federation::http_signatures::generate_actor_keypair()
            .expect("generate keypair");
        let club = NewClub {
            slug,
            name,
            status,
            summary: None,
            category: Some("sports"),
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: None,
            postal_code: None,
            locality: None,
            lat: Some(49.23),
            lon: Some(7.0),
            keys: &keys,
        };
        self.insert_club_full(&club).await
    }

    /// Inserts a club via `db::actors::insert_club` with the given fields.
    pub async fn insert_club_full(&self, club: &NewClub<'_>) -> i64 {
        insert_club(&self.state.db, &self.state.config, club)
            .await
            .expect("insert club")
            .id
    }

    /// Inserts an event directly into the database.
    pub async fn insert_event(&self, actor_id: i64, uuid: &str, name: &str, start: &str) {
        sqlx::query(
            "INSERT INTO event (uuid, actor_id, name, start_time, location_name, locality, lat, lon)
             VALUES (?, ?, ?, ?, 'Turnhalle Musterdorf', 'Musterdorf', 49.23, 7.0)",
        )
        .bind(uuid)
        .bind(actor_id)
        .bind(name)
        .bind(start)
        .execute(&self.state.db)
        .await
        .expect("insert event");
    }

    /// Creates an account the way the CLI does (§4.1: verified), with an
    /// Argon2id-hashed password; returns the account id.
    pub async fn insert_account(
        &self,
        actor_id: Option<i64>,
        email: &str,
        password: &str,
        is_admin: bool,
    ) -> i64 {
        let hash = clubpub::db::accounts::hash_password(password)
            .await
            .expect("hash password");
        clubpub::db::accounts::create_account(
            &self.state.db,
            actor_id,
            email,
            &hash,
            is_admin,
            Some("2026-12-18T10:00:00Z"),
        )
        .await
        .expect("create account")
        .id
    }

    /// `POST /api/v1/auth/login` with a JSON body and a same-origin `Origin`
    /// header (the CSRF check of §5.10.2 requires it on non-GET requests).
    pub async fn login(&self, email: &str, password: &str) -> Response<Body> {
        let body = serde_json::json!({"email": email, "password": password});
        self.request(
            Request::post("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, self.state.config.web_base_url())
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    /// `POST` with a JSON body and a same-origin `Origin` header.
    pub async fn post_json(&self, uri: &str, body: serde_json::Value) -> Response<Body> {
        self.request(
            Request::post(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, self.state.config.web_base_url())
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    /// `POST /api/v1/auth/logout` with the session cookie and a same-origin
    /// `Origin` header.
    pub async fn logout(&self, cookie_value: &str) -> Response<Body> {
        self.request(
            Request::post("/api/v1/auth/logout")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, self.state.config.web_base_url())
                .header(header::COOKIE, format!("__Host-session={cookie_value}"))
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
    }

    /// Extracts the `__Host-session` cookie value from a `Set-Cookie` header.
    pub fn session_cookie(response: &Response<Body>) -> Option<String> {
        let cookie = response.headers().get(header::SET_COOKIE)?.to_str().ok()?;
        cookie
            .split(';')
            .next()?
            .split_once('=')
            .filter(|(name, _)| *name == "__Host-session")
            .map(|(_, value)| value.to_owned())
    }

    /// `GET /api/v1/auth/me` with the given session cookie value.
    pub async fn me_with(&self, cookie_value: &str) -> Response<Body> {
        self.request(
            Request::get("/api/v1/auth/me")
                .header(header::COOKIE, format!("__Host-session={cookie_value}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    /// Runs a request with the session cookie and a same-origin `Origin`
    /// header (§5.10.2 CSRF check).
    pub async fn authed(&self, request: Request<Body>, cookie_value: &str) -> Response<Body> {
        let (mut parts, body) = request.into_parts();
        parts.headers.insert(
            header::COOKIE,
            axum::http::HeaderValue::from_str(&format!("__Host-session={cookie_value}")).unwrap(),
        );
        parts.headers.insert(
            header::ORIGIN,
            axum::http::HeaderValue::from_str(&self.state.config.web_base_url()).unwrap(),
        );
        self.request(Request::from_parts(parts, body)).await
    }

    /// Authenticated `GET`.
    pub async fn authed_get(&self, uri: &str, cookie_value: &str) -> Response<Body> {
        self.authed(Request::get(uri).body(Body::empty()).unwrap(), cookie_value)
            .await
    }

    /// Authenticated `POST`/`PATCH`/`PUT`/`DELETE` with a JSON body.
    pub async fn authed_json(
        &self,
        method: axum::http::Method,
        uri: &str,
        cookie_value: &str,
        body: serde_json::Value,
    ) -> Response<Body> {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.authed(req, cookie_value).await
    }
}

/// A ready-made `actor` row (active club with address, coordinates and
/// category `sports`) for tests that build AS2 objects directly.
pub fn test_actor_row() -> clubpub::db::models::Actor {
    clubpub::db::models::Actor {
        id: 1,
        kind: "group".to_owned(),
        slug: "tv-musterdorf".to_owned(),
        ap_id: "https://vereine.example/v/tv-musterdorf".to_owned(),
        name: "TV Musterdorf 1890 e.V.".to_owned(),
        summary: String::new(),
        category: Some("sports".to_owned()),
        legal_form: None,
        register_nr: None,
        register_court: None,
        website: None,
        street: Some("Hauptstr. 1".to_owned()),
        postal_code: Some("66123".to_owned()),
        locality: Some("Musterdorf".to_owned()),
        lat: Some(49.23),
        lon: Some(7.0),
        osm_ref: None,
        status: "active".to_owned(),
        status_reason: None,
        approved_at: None,
        discoverable: true,
        private_key_pem: None,
        public_key_pem: "PUBLIC".to_owned(),
        created_at: "2026-12-15T00:00:00Z".to_owned(),
        updated_at: "2026-12-15T00:00:00Z".to_owned(),
    }
}

/// A ready-made `event` row; override fields per test case.
pub fn test_event_row(
    uuid: &str,
    start: &str,
    end: Option<&str>,
    all_day: bool,
) -> clubpub::db::models::Event {
    clubpub::db::models::Event {
        uuid: uuid.to_owned(),
        actor_id: 1,
        name: "Sommerfest 2027".to_owned(),
        content: "Kaffee, Kuchen, Kinderturnen.".to_owned(),
        category: None,
        start_time: start.to_owned(),
        end_time: end.map(|e| e.to_owned()),
        previous_start_time: None,
        federate_after: None,
        timezone: "Europe/Berlin".to_owned(),
        all_day,
        status: "scheduled".to_owned(),
        location_name: Some("Turnhalle Musterdorf".to_owned()),
        street: Some("Hauptstr. 1".to_owned()),
        postal_code: Some("66123".to_owned()),
        locality: Some("Musterdorf".to_owned()),
        lat: Some(49.23),
        lon: Some(7.0),
        sequence: 0,
        likes_count: 0,
        announces_count: 0,
        published: "2027-05-01T10:00:00Z".to_owned(),
        updated: None,
        deleted: None,
    }
}

pub async fn body_string(response: Response<Body>) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

pub async fn body_json(response: Response<Body>) -> serde_json::Value {
    serde_json::from_str(&body_string(response).await).expect("JSON")
}

impl TestApp {
    /// Injects the recording mail transport (§5.11.7) into the app state, so
    /// mails are queued as `mail_job` and "sent" through it; the test reads
    /// them from the returned shared handle (also after running the mail
    /// worker).
    pub fn use_test_mail_transport(&self) -> std::sync::Arc<clubpub::mail::TestMailTransport> {
        let transport: std::sync::Arc<clubpub::mail::TestMailTransport> = Default::default();
        let any: std::sync::Arc<dyn clubpub::mail::MailTransport> = transport.clone();
        *self
            .state
            .mail_transport
            .write()
            .expect("mail transport lock") = Some(any);
        transport
    }

    /// All `pending_mail` rows (mails without SMTP or after failed sends,
    /// §5.11.1/§5.11.7), oldest first.
    pub async fn pending_mails(&self) -> Vec<clubpub::db::models::PendingMail> {
        sqlx::query_as("SELECT * FROM pending_mail ORDER BY id")
            .fetch_all(&self.state.db)
            .await
            .expect("pending_mail")
    }

    /// All `mail_job` rows (durable queue, §5.11.7), oldest first.
    pub async fn mail_jobs(&self) -> Vec<clubpub::db::models::MailJob> {
        sqlx::query_as("SELECT * FROM mail_job ORDER BY id")
            .fetch_all(&self.state.db)
            .await
            .expect("mail_job")
    }

    /// Extracts the first `https://` link of a mail body (up to the next
    /// whitespace, without trailing sentence punctuation).
    pub fn first_link(body: &str) -> &str {
        let start = body.find("https://").expect("link in the mail body");
        let end = body[start..]
            .find(char::is_whitespace)
            .map(|offset| start + offset)
            .unwrap_or(body.len());
        let mut link = &body[start..end];
        while matches!(
            link.as_bytes().last(),
            Some(b'.' | b',' | b';' | b':' | b')' | b'!')
        ) {
            link = &link[..link.len() - 1];
        }
        link
    }

    /// The `token` query parameter of a URL.
    pub fn token_of(url: &str) -> String {
        let after = url.split("token=").nth(1).expect("token parameter");
        after.split('&').next().expect("token value").to_owned()
    }
}

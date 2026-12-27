//! Mails (spec §5.11.7): templates M-01 to M-12 in the instance language
//! (§5.14), sent via `[smtp]` or stored in `pending_mail` (§5.11.1). Every
//! mail is first written to the durable queue `mail_job` in the same
//! transaction as the change that triggers it (ADR 0019); a worker beside
//! the delivery worker sends it and retries a failed send 3 times over 30
//! minutes, after which the mail is kept as a `pending_mail` row.
//! Recipient addresses never appear in application logs (§5.7.3).
//!
//! Spec: §5.11.1, §5.11.7, §5.13.2, ADR 0019

use crate::config::Config;
use crate::federation::FedData;
use crate::locale::Locale;

pub mod worker;

/// RFC 3339 UTC now (storage convention §5.3).
fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The twelve mail templates of §5.11.7.
///
/// Spec: §5.11.7
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MailId {
    M01,
    M02,
    M03,
    M04,
    M05,
    M06,
    M07,
    M08,
    M09,
    M10,
    M11,
    M12,
    M13,
    M14,
    M15,
}

impl MailId {
    /// Storage code of the template (column `kind`, §5.3).
    ///
    /// Spec: §5.3 `mail_job`/`pending_mail`
    pub fn as_str(self) -> &'static str {
        match self {
            MailId::M01 => "m01",
            MailId::M02 => "m02",
            MailId::M03 => "m03",
            MailId::M04 => "m04",
            MailId::M05 => "m05",
            MailId::M06 => "m06",
            MailId::M07 => "m07",
            MailId::M08 => "m08",
            MailId::M09 => "m09",
            MailId::M10 => "m10",
            MailId::M11 => "m11",
            MailId::M12 => "m12",
            MailId::M13 => "m13",
            MailId::M14 => "m14",
            MailId::M15 => "m15",
        }
    }

    /// Parses a storage code of the `kind` column (§5.3).
    ///
    /// Spec: §5.3 `mail_job`/`pending_mail`
    pub fn from_kind(kind: &str) -> Option<MailId> {
        MailId::ALL.into_iter().find(|id| id.as_str() == kind)
    }

    /// All templates (for tests).
    ///
    /// Spec: §5.11.7
    pub const ALL: [MailId; 15] = [
        MailId::M01,
        MailId::M02,
        MailId::M03,
        MailId::M04,
        MailId::M05,
        MailId::M06,
        MailId::M07,
        MailId::M08,
        MailId::M09,
        MailId::M10,
        MailId::M11,
        MailId::M12,
        MailId::M13,
        MailId::M14,
        MailId::M15,
    ];
}

/// Placeholders of the §5.11.7 bodies. `{instance}` is `[instance] name`,
/// links are built from `[web]` (§5.7.2) – never hard-coded paths. `{date}`
/// is formatted by the locale (`Locale::mail_date`); `{flags}` are warning
/// codes of the registration (§5.10.5 `AdminClub.flags`) translated by the
/// locale. Only the fields a template uses are read.
///
/// Spec: §5.11.7, §5.7.2
#[derive(Default)]
pub struct MailParams<'a> {
    /// `[instance] name` (`{instance}`).
    pub instance: &'a str,
    /// `[web] base_url` (signature).
    pub web_base_url: String,
    /// Verification link (M-01, built from `[web] verify_email`).
    pub link: &'a str,
    /// Club display name (M-02 to M-06, M-10).
    pub club: &'a str,
    /// Club slug (M-02).
    pub slug: &'a str,
    /// Club locality (M-02).
    pub locality: &'a str,
    /// Warning codes of the registration (M-02, §5.10.5 `flags`).
    pub flags: &'a [&'a str],
    /// Admin club link (M-02, `[web] admin_club`).
    pub admin_link: &'a str,
    /// Club handle `@slug@domain` (M-03).
    pub handle: &'a str,
    /// Club web URL (M-03, `[web] club`).
    pub club_url: &'a str,
    /// Login link (M-03, `[web] login`).
    pub login_link: &'a str,
    /// Reason (M-04, M-05).
    pub reason: &'a str,
    /// Operator email (M-04, M-05, M-08, M-09; `[legal] operator_email`,
    /// else `admin_email`).
    pub operator_email: String,
    /// Local date of the change (M-08, M-09, M-10; `Locale::mail_date`).
    pub date: &'a str,
    /// Password reset link (M-08, M-12, `[web] reset_password`).
    pub reset_link: &'a str,
    /// New email address (M-09).
    pub new_email: &'a str,
    /// Number of open reports (M-11).
    pub count: usize,
    /// Joined report list (M-11).
    pub list: &'a str,
    /// Admin reports link (M-11, `[web] admin_reports`).
    pub reports_link: &'a str,
    /// Host name of the feed URL only, never the full URL (M-13, M-14;
    /// §5.15.7: source URLs may contain sensitive query values).
    pub feed_name: &'a str,
    /// Error code of the failed feed poll (M-13; never a URL or body).
    pub error_code: &'a str,
    /// Feed source page link (M-13, M-14, `[web] feed_source`).
    pub feed_source_link: &'a str,
    /// Feed review queue link (M-15, `[web] feed_review`).
    pub feed_review_link: &'a str,
}

/// A rendered mail: template id, recipient address, subject and body (the
/// body ends with the signature `– {instance}\n{web.base_url}`, §5.11.7).
///
/// Spec: §5.11.7
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingMail {
    /// Template of §5.11.7 (`kind` column).
    pub kind: MailId,
    /// Recipient address (`to_address`).
    pub to: String,
    /// Subject.
    pub subject: String,
    /// Body, UTF-8 plain text.
    pub body: String,
}

/// Renders a mail of §5.11.7 in the instance language (§5.14). Links must
/// already be built from `[web]` (the caller fills `MailParams`).
///
/// Spec: §5.11.7, §5.14
pub fn render(locale: Locale, kind: MailId, to: &str, p: &MailParams) -> OutgoingMail {
    let (subject, body) = locale.mail(kind, p);
    OutgoingMail {
        kind,
        to: to.to_owned(),
        subject,
        body,
    }
}

/// The operator email a mail answers to: `[legal] operator_email`, else
/// `admin_email` (§5.11.7 `{operator_email}`; `[legal]` may be absent in
/// development).
///
/// Spec: §5.11.7, §5.7.2
pub fn operator_email(config: &Config) -> &str {
    config
        .legal
        .as_ref()
        .filter(|legal| !legal.operator_email.is_empty())
        .map(|legal| legal.operator_email.as_str())
        .unwrap_or(&config.admin_email)
}

/// Convenience wrapper: `MailParams` pre-filled with the instance name, the
/// web base URL and the operator email of `data.config` (§5.11.7).
///
/// Spec: §5.11.7, §5.7.2
pub fn params_of<F>(data: &FedData, overrides: F) -> MailParams<'_>
where
    F: FnOnce(&mut MailParams<'_>),
{
    let mut p = MailParams {
        instance: &data.config.instance.name,
        web_base_url: data.config.web_base_url(),
        operator_email: operator_email(&data.config).to_owned(),
        ..MailParams::default()
    };
    overrides(&mut p);
    p
}

/// Sending transport of a mail (§5.11.7, ADR 0019): SMTP in production, a
/// recording implementation in tests. It is part of the application state,
/// so tests can inspect what was sent.
///
/// Spec: §5.11.7, ADR 0019
#[async_trait::async_trait]
pub trait MailTransport: Send + Sync {
    /// Sends one mail. An error means the send failed; the worker retries
    /// it per §5.11.7.
    async fn send(&self, mail: &OutgoingMail) -> anyhow::Result<()>;
}

/// SMTP transport via `lettre` (ADR 0019), built once at startup from
/// `[smtp]`. The TLS mode is [`SmtpConfig::security`]: `starttls` uses
/// `starttls_relay()` (STARTTLS required, never plain text), `tls` uses
/// `relay()` (implicit TLS – despite its name, lettre's `relay()` is not
/// STARTTLS), `none` only a local relay. Authentication is used when
/// `[smtp] username` and `password` are set.
///
/// Spec: §5.11.7, §5.7.2 `[smtp]`, ADR 0019
pub struct SmtpMailTransport {
    transport: lettre::AsyncSmtpTransport<lettre::Tokio1Executor>,
    from: String,
}

impl SmtpMailTransport {
    /// Builds the transport from `[smtp]`; fails on an invalid host or
    /// sender address (startup aborts, §5.7.1).
    ///
    /// Spec: §5.7.2, §5.7.1
    pub fn new(smtp: &crate::config::SmtpConfig) -> anyhow::Result<Self> {
        Self::with_security(smtp, smtp.security())
    }

    /// Builds the transport with the given TLS mode.
    fn with_security(
        smtp: &crate::config::SmtpConfig,
        security: crate::config::SmtpSecurity,
    ) -> anyhow::Result<Self> {
        use crate::config::SmtpSecurity;
        use std::str::FromStr as _;
        type Smtp = lettre::AsyncSmtpTransport<lettre::Tokio1Executor>;
        let builder = match security {
            SmtpSecurity::Starttls => Smtp::starttls_relay(&smtp.host)?,
            SmtpSecurity::Tls => Smtp::relay(&smtp.host)?,
            SmtpSecurity::None => {
                Smtp::builder_dangerous(&smtp.host).tls(lettre::transport::smtp::client::Tls::None)
            }
        };
        let builder = builder.port(smtp.port);
        let builder = if smtp.auth_enabled() {
            builder.credentials(lettre::transport::smtp::authentication::Credentials::new(
                smtp.username.clone(),
                smtp.password.clone(),
            ))
        } else {
            builder
        };
        let transport = builder.build();
        let from = lettre::message::Mailbox::from_str(&smtp.from)
            .map_err(|err| anyhow::anyhow!("invalid [smtp] from: {err}"))?;
        Ok(Self {
            transport,
            from: to_string(&from),
        })
    }
}

/// `Mailbox` as the RFC 5322 string the `Message` builder takes.
fn to_string(mailbox: &lettre::message::Mailbox) -> String {
    match &mailbox.name {
        Some(name) => format!("{name} <{}>", mailbox.email),
        None => mailbox.email.to_string(),
    }
}

#[async_trait::async_trait]
impl MailTransport for SmtpMailTransport {
    /// Sends one plain-text UTF-8 mail (§5.11.7) with sender `[smtp] from`.
    ///
    /// Spec: §5.11.7
    async fn send(&self, mail: &OutgoingMail) -> anyhow::Result<()> {
        use lettre::message::{header::ContentType, Mailbox, Message};
        use lettre::AsyncTransport as _;
        use std::str::FromStr as _;
        let message = Message::builder()
            .from(Mailbox::from_str(&self.from)?)
            .to(Mailbox::from_str(&mail.to)?)
            .subject(&mail.subject)
            .header(ContentType::TEXT_PLAIN)
            .body(mail.body.clone())?;
        self.transport.send(message).await?;
        Ok(())
    }
}

/// Records mails in memory instead of sending them (tests; the state can
/// be inspected by the test through the shared `Arc`).
///
/// Spec: §5.11.7 (test transport)
#[derive(Default)]
pub struct TestMailTransport {
    /// Mails "sent" so far.
    pub sent: std::sync::Mutex<Vec<OutgoingMail>>,
}

#[async_trait::async_trait]
impl MailTransport for TestMailTransport {
    async fn send(&self, mail: &OutgoingMail) -> anyhow::Result<()> {
        self.sent
            .lock()
            .map_err(|_| anyhow::anyhow!("test transport lock"))?
            .push(mail.clone());
        Ok(())
    }
}

/// Whether mails are sent via SMTP (`[smtp]` configured): queued to
/// `mail_job`; otherwise they are stored as `pending_mail` directly
/// (§5.11.1, §5.11.7).
///
/// Spec: §5.11.1, §5.11.7
pub fn smtp_enabled(data: &FedData) -> bool {
    data.mail_transport
        .read()
        .map(|transport| transport.is_some())
        .unwrap_or(false)
}

/// The configured transport, if any (tests inject a `TestMailTransport`).
///
/// Spec: §5.11.7, ADR 0019
pub fn transport_of(data: &FedData) -> Option<std::sync::Arc<dyn MailTransport>> {
    data.mail_transport
        .read()
        .ok()
        .and_then(|guard| guard.clone())
}

/// Builds and stores the SMTP transport from `[smtp]` (none without the
/// section); called at startup (§5.7.1 – an invalid `[smtp]` aborts).
///
/// Spec: §5.7.1, §5.7.2, §5.11.7
pub fn init_transport(state: &crate::AppState, config: &Config) -> anyhow::Result<()> {
    if let Some(smtp) = &config.smtp {
        let transport = SmtpMailTransport::new(smtp)?;
        if let Ok(mut guard) = state.mail_transport.write() {
            *guard = Some(std::sync::Arc::new(transport));
        }
    }
    Ok(())
}

/// Inserts a mail into the durable queue `mail_job` (§5.11.7, ADR 0019);
/// the mail worker sends it. Works with a pool or a transaction (the
/// insert belongs into the same transaction as the triggering change).
///
/// Spec: §5.11.7, §5.3 `mail_job`
pub async fn insert_job<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    mail: &OutgoingMail,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO mail_job (kind, to_address, subject, body, next_attempt_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(mail.kind.as_str())
    .bind(&mail.to)
    .bind(&mail.subject)
    .bind(&mail.body)
    .bind(now_str())
    .execute(executor)
    .await?;
    Ok(())
}

/// Stores a mail as a `pending_mail` row (§5.11.1, §5.11.7): without
/// `[smtp]` or after failed sends; the admin lists them via
/// `GET /api/v1/admin/mail` (§5.10.3, #107) and passes the link on.
///
/// Spec: §5.11.1, §5.11.7, §5.3 `pending_mail`
pub async fn insert_pending<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    mail: &OutgoingMail,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO pending_mail (kind, to_address, subject, body) VALUES (?, ?, ?, ?)")
        .bind(mail.kind.as_str())
        .bind(&mail.to)
        .bind(&mail.subject)
        .bind(&mail.body)
        .execute(executor)
        .await?;
    Ok(())
}

/// Queues a mail per §5.11.7: `mail_job` with SMTP, `pending_mail` without.
/// For a change that must be atomic with its mail, call [`insert_job`] /
/// [`insert_pending`] inside the transaction instead.
///
/// Spec: §5.11.1, §5.11.7
pub async fn queue(data: &FedData, mail: &OutgoingMail) -> crate::Result<()> {
    if smtp_enabled(data) {
        insert_job(&data.db, mail).await?;
    } else {
        insert_pending(&data.db, mail).await?;
    }
    Ok(())
}

/// Whether an M-12 went to this address within the last 24 h (§5.11.7: at
/// most one M-12 per address per 24 h) – answered from the database, so it
/// survives a restart (ADR 0019).
///
/// Spec: §5.11.7
pub async fn m12_recent(
    executor: impl sqlx::Executor<'_, Database = sqlx::Sqlite>,
    address: &str,
) -> Result<bool, sqlx::Error> {
    let day_ago = (chrono::Utc::now() - chrono::Duration::hours(24))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let recent: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM mail_job WHERE kind = 'm12' AND to_address = ? AND created_at > ?
         UNION ALL SELECT 1 FROM pending_mail WHERE kind = 'm12' AND to_address = ? AND created_at > ?
         LIMIT 1",
    )
    .bind(address.to_lowercase())
    .bind(&day_ago)
    .bind(address.to_lowercase())
    .bind(&day_ago)
    .fetch_optional(executor)
    .await?;
    Ok(recent.is_some())
}

/// Queues M-12 (§5.11.7): at most one per address per 24 h.
///
/// Spec: §5.11.7
pub async fn queue_m12(data: &FedData, mail: &OutgoingMail) -> crate::Result<()> {
    if m12_recent(&data.db, &mail.to).await? {
        return Ok(()); // throttled (§5.11.7)
    }
    queue(data, mail).await
}

#[cfg(test)]
mod smtp_transport_tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    /// Sends one mail against a fake SMTP server that only writes the
    /// greeting, and returns the first bytes the client answers with.
    async fn first_client_bytes(security: crate::config::SmtpSecurity) -> Vec<u8> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(b"220 test ESMTP\r\n").await.unwrap();
            let mut buf = vec![0u8; 64];
            let n = socket.read(&mut buf).await.unwrap();
            buf.truncate(n);
            buf
        });
        let smtp = crate::config::SmtpConfig {
            host: "localhost".into(),
            port,
            security_mode: None,
            username: "u".into(),
            password: "p".into(),
            from: "ClubPub <noreply@vereine.example>".into(),
        };
        let transport = SmtpMailTransport::with_security(&smtp, security).unwrap();
        let mail = OutgoingMail {
            kind: MailId::M01,
            to: "club@vereine.example".into(),
            subject: "s".into(),
            body: "b".into(),
        };
        let timeout = std::time::Duration::from_secs(5);
        let _ = tokio::time::timeout(timeout, transport.send(&mail)).await;
        tokio::time::timeout(timeout, server)
            .await
            .unwrap()
            .unwrap()
    }

    /// Spec: §5.7.2 `[smtp]` – STARTTLS speaks plain SMTP first
    /// (regression: implicit TLS was used on port 587, so no mail was sent).
    #[tokio::test]
    async fn starttls_mode_greets_in_plain_text() {
        let bytes = first_client_bytes(crate::config::SmtpSecurity::Starttls).await;
        assert!(bytes.starts_with(b"EHLO"), "got {bytes:?}");
    }

    /// Spec: §5.7.2 `[smtp]` – implicit TLS starts with a TLS handshake.
    #[tokio::test]
    async fn implicit_tls_mode_starts_with_a_handshake() {
        let bytes = first_client_bytes(crate::config::SmtpSecurity::Tls).await;
        assert_eq!(
            bytes.first(),
            Some(&0x16),
            "TLS handshake record, got {bytes:?}"
        );
    }
}

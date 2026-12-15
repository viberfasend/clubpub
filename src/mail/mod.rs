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
        }
    }

    /// All templates (for tests).
    ///
    /// Spec: §5.11.7
    pub const ALL: [MailId; 12] = [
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

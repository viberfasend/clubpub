//! German locale (Saarland pilot, §5.14): date/place line patterns of §5.4.3
//! (`Sa, 12.06.2027, 14:00–18:00 Uhr`, `Sa, 12.06.2027 (ganztägig)`), status
//! prefixes (`❌ Abgesagt`, `⏳ Verschoben (bisher: …)`), category labels of
//! §5.9.6, the RSS title date of §5.9.5 (`12.06.2027 – …`) and the built-in
//! self-declaration of §5.11.1. All German server-generated text lives in
//! this module (and its tests).
//!
//! Spec: §5.14, §5.4.3, §5.9.5, §5.9.6, §5.11.1

use crate::domain::category::Category;

/// Weekday abbreviations, index = `chrono::Weekday::num_days_from_monday()`
/// (0 = Monday).
///
/// Spec: §5.4.3 date/place line
pub const WEEKDAYS: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];

/// Suffix after a time of day: ` Uhr`.
///
/// Spec: §5.4.3 date/place line
pub const TIME_SUFFIX: &str = " Uhr";

/// "ganztägig" marker for all-day events.
///
/// Spec: §5.4.3 date/place line
pub const ALL_DAY: &str = "ganztägig";

/// Status prefix of a cancelled event.
///
/// Spec: §5.4.3 status prefixes
pub const CANCELLED: &str = "❌ Abgesagt";

/// Status prefix of a postponed event.
///
/// Spec: §5.4.3 status prefixes
pub const POSTPONED: &str = "⏳ Verschoben";

/// "bisher: " before the previous start time of a postponed event.
///
/// Spec: §5.4.3 status prefixes
pub const POSTPONED_WAS: &str = "bisher: ";

/// Category labels in the order of `Category::ALL` (§5.9.6 `de` column).
///
/// Spec: §5.9.6
pub const CATEGORY_LABELS: [&str; 13] = [
    "Sport",
    "Musik",
    "Kultur & Theater",
    "Feuerwehr & Rettung",
    "Soziales & Gesundheit",
    "Natur & Umwelt",
    "Heimat & Brauchtum",
    "Kirche & Religion",
    "Jugend & Familie",
    "Bildung & Wissenschaft",
    "Hobby & Freizeit",
    "Politik & Bürgerinitiativen",
    "Sonstiges",
];

/// Label of a category in this locale.
///
/// Spec: §5.9.6
pub fn category_label(category: Category) -> &'static str {
    let index = Category::ALL
        .iter()
        .position(|c| *c == category)
        .unwrap_or(Category::ALL.len() - 1);
    CATEGORY_LABELS[index]
}

/// Built-in self-declaration text of the Saarland pilot (§5.11.1), used
/// when `[legal] declaration_path` has no file.
///
/// Spec: §5.11.1
pub const DECLARATION: &str = "Wir sind ein Verein mit Sitz im Saarland. Ich bin berechtigt, \
     den Verein im Internet zu vertreten. Die Angaben sind richtig. Der Verein verfolgt keine \
     verfassungsfeindlichen oder strafbaren Zwecke und akzeptiert die Nutzungsregeln. Die \
     eingegebenen Kontaktdaten dürfen veröffentlicht werden.";

use crate::mail::{MailId, MailParams};

/// Subject and body of a mail of §5.11.7, German (formal „Sie“), verbatim
/// from the spec. The body ends with the signature `– {instance}\n{web.base_url}`;
/// `{flags}` (M-02) lists the registration warnings as sentences with a
/// trailing space, so the body is also correct without warnings.
///
/// Spec: §5.11.7, §5.14
pub fn mail(id: MailId, p: &MailParams<'_>) -> (String, String) {
    let (subject, body) = match id {
        MailId::M01 => (
            format!("{}: Bitte E-Mail-Adresse bestätigen", p.instance),
            format!(
                "Guten Tag, bitte bestätigen Sie Ihre E-Mail-Adresse für {} mit diesem Link: {}. \
                 Der Link ist 24 Stunden gültig. Wenn Sie sich nicht registriert haben, ignorieren \
                 Sie diese E-Mail.",
                p.instance, p.link
            ),
        ),
        MailId::M02 => (
            format!("{}: Neue Registrierung – {}", p.instance, p.club),
            format!(
                "Ein neuer Verein wartet auf Freigabe: {} ({}), {}. {}Prüfen: {}",
                p.club,
                p.slug,
                p.locality,
                flags_text(p.flags),
                p.admin_link
            ),
        ),
        MailId::M03 => (
            format!("{}: Ihr Verein ist freigeschaltet", p.instance),
            format!(
                "Ihr Verein {} ist jetzt freigeschaltet. Im Fediverse ist er unter {} zu finden, \
                 im Web unter {}. Anmelden: {}",
                p.club, p.handle, p.club_url, p.login_link
            ),
        ),
        MailId::M04 => (
            format!("{}: Ihre Registrierung wurde abgelehnt", p.instance),
            format!(
                "Ihre Registrierung für {} wurde abgelehnt. Begründung: {}. Bei Fragen antworten \
                 Sie bitte an {}.",
                p.club, p.reason, p.operator_email
            ),
        ),
        MailId::M05 => (
            format!("{}: Ihr Verein wurde gesperrt", p.instance),
            format!(
                "Ihr Verein {} wurde gesperrt und ist nicht mehr öffentlich sichtbar. \
                 Begründung: {}. Bei Fragen antworten Sie bitte an {}.",
                p.club, p.reason, p.operator_email
            ),
        ),
        MailId::M06 => (
            format!("{}: Ihre Sperre wurde aufgehoben", p.instance),
            format!(
                "Die Sperre für {} wurde aufgehoben. Der Verein ist wieder öffentlich sichtbar.",
                p.club
            ),
        ),
        MailId::M07 => (
            format!("{}: Passwort zurücksetzen", p.instance),
            format!(
                "Sie können Ihr Passwort mit diesem Link neu setzen: {}. Der Link ist eine Stunde \
                 gültig. Wenn Sie das nicht angefordert haben, ignorieren Sie diese E-Mail; Ihr \
                 Passwort bleibt unverändert.",
                p.link
            ),
        ),
        MailId::M08 => (
            format!("{}: Ihr Passwort wurde geändert", p.instance),
            format!(
                "Ihr Passwort wurde am {} geändert. Alle anderen Anmeldungen wurden beendet. Waren \
                 Sie das nicht, setzen Sie Ihr Passwort sofort zurück: {}, und schreiben Sie an {}.",
                p.date, p.reset_link, p.operator_email
            ),
        ),
        MailId::M09 => (
            format!("{}: Ihre E-Mail-Adresse wurde geändert", p.instance),
            format!(
                "Die E-Mail-Adresse Ihres Kontos wurde am {} auf {} geändert. Waren Sie das nicht, \
                 schreiben Sie bitte sofort an {}.",
                p.date, p.new_email, p.operator_email
            ),
        ),
        MailId::M10 => (
            format!("{}: Ihr Verein wurde gelöscht", p.instance),
            format!(
                "Ihr Verein {} wurde am {} gelöscht. Die Löschung wurde an die Server im Fediverse \
                 gemeldet; Kopien auf fremden Servern können wir nicht technisch zurückholen.",
                p.club, p.date
            ),
        ),
        MailId::M11 => (
            format!("{}: Neue Meldungen ({})", p.instance, p.count),
            format!(
                "Es gibt {} neue Meldungen: {}. Bearbeiten: {}",
                p.count, p.list, p.reports_link
            ),
        ),
        MailId::M12 => (
            format!(
                "{}: Registrierungsversuch mit Ihrer E-Mail-Adresse",
                p.instance
            ),
            format!(
                "Jemand hat versucht, mit Ihrer E-Mail-Adresse ein Konto bei {} anzulegen oder sie \
                 einem anderen Konto zuzuordnen. Ihr Konto bleibt unverändert. Haben Sie Ihr \
                 Passwort vergessen? {}. Waren Sie das nicht, können Sie diese E-Mail ignorieren.",
                p.instance, p.reset_link
            ),
        ),
        MailId::M13 => (
            format!("{}: Problem mit einem Feed", p.instance),
            format!(
                "Der Feed {} konnte nicht verarbeitet werden ({}). Die automatische Verarbeitung \
                 ist vorerst unterbrochen. Prüfen Sie die Quelle: {}",
                p.feed_name, p.error_code, p.feed_source_link
            ),
        ),
        MailId::M14 => (
            format!("{}: Feed wieder erreichbar", p.instance),
            format!(
                "Der Feed {} ist wieder erreichbar. Die automatische Verarbeitung wird \
                 fortgesetzt. Prüfen Sie die Eintragsliste: {}",
                p.feed_name, p.feed_source_link
            ),
        ),
        MailId::M15 => (
            format!("{}: {} Feed-Einträge zur Prüfung", p.instance, p.count),
            format!(
                "{} importierte Einträge warten auf Ihre Prüfung: {}. Diese Einträge werden bis \
                 zur Freigabe nicht veröffentlicht.",
                p.count, p.feed_review_link
            ),
        ),
    };
    (subject, sign(p, &body))
}

/// The signature every mail body ends with (§5.11.7):
/// `– {instance}\n{web.base_url}`.
///
/// Spec: §5.11.7
fn sign(p: &MailParams<'_>, body: &str) -> String {
    format!("{body}\n\n– {}\n{}", p.instance, p.web_base_url)
}

/// `{flags}` of M-02: the warning codes translated to sentences, joined
/// with spaces, with a trailing space – empty when there are no warnings
/// (the spec body „{flags} Prüfen:“ then reads „Prüfen:“).
///
/// Spec: §5.11.7, §5.10.5
fn flags_text(flags: &[&str]) -> String {
    let mut text = String::new();
    for code in flags {
        text.push_str(mail_flag(code));
        text.push_str(". ");
    }
    text
}

/// Label of a registration warning code (§5.10.5 `AdminClub.flags`) in
/// German; an unknown code is passed through.
///
/// Spec: §5.11.7, §5.10.5
pub fn mail_flag(code: &str) -> &str {
    match code {
        "postal_code_outside_region" => "Postleitzahl außerhalb der Region",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_complete() {
        assert_eq!(WEEKDAYS.len(), 7);
        assert_eq!(CATEGORY_LABELS.len(), Category::ALL.len());
        for cat in Category::ALL {
            assert!(!category_label(cat).is_empty());
        }
    }
}

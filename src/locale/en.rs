//! English locale (default, §5.14): date/place line patterns of §5.4.3
//! (`Sat, 12 Jun 2027, 14:00–18:00`, `Sat, 12 Jun 2027 (all day)`), status
//! prefixes (`❌ Cancelled`, `⏳ Postponed (was: …)`), category labels of
//! §5.9.6, the RSS title date of §5.9.5 (`12 Jun 2027 – …`) and the built-in
//! self-declaration of §5.11.1.
//!
//! Spec: §5.14, §5.4.3, §5.9.5, §5.9.6, §5.11.1

use crate::domain::category::Category;

/// Weekday abbreviations, index = `chrono::Weekday::num_days_from_monday()`
/// (0 = Monday).
///
/// Spec: §5.4.3 date/place line
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Month abbreviations, index = month − 1.
///
/// Spec: §5.4.3 date/place line
pub const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Suffix after a time of day: none in English.
///
/// Spec: §5.4.3 date/place line
pub const TIME_SUFFIX: &str = "";

/// "all day" marker for all-day events.
///
/// Spec: §5.4.3 date/place line
pub const ALL_DAY: &str = "all day";

/// Status prefix of a cancelled event.
///
/// Spec: §5.4.3 status prefixes
pub const CANCELLED: &str = "❌ Cancelled";

/// Status prefix of a postponed event.
///
/// Spec: §5.4.3 status prefixes
pub const POSTPONED: &str = "⏳ Postponed";

/// "was: " before the previous start time of a postponed event.
///
/// Spec: §5.4.3 status prefixes
pub const POSTPONED_WAS: &str = "was: ";

/// Category labels in the order of `Category::ALL` (§5.9.6 `en` column).
///
/// Spec: §5.9.6
pub const CATEGORY_LABELS: [&str; 13] = [
    "Sports",
    "Music",
    "Culture & theatre",
    "Fire & rescue",
    "Social & health",
    "Nature & environment",
    "Heritage & traditions",
    "Church & faith",
    "Youth & family",
    "Education & science",
    "Hobbies & leisure",
    "Politics & civic action",
    "Other",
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

/// Built-in self-declaration text (§5.11.1), used when `[legal]
/// declaration_path` has no file.
///
/// Spec: §5.11.1
pub const DECLARATION: &str = "We are a club. I am authorised to represent it online. \
     The details are correct. The club accepts the terms of use, and the contact details may be published.";

use crate::mail::{MailId, MailParams};

/// Subject and body of a mail of §5.11.7 in English: the same mails,
/// placeholders and structure as the German texts of the spec. The body
/// ends with the signature `– {instance}\n{web.base_url}`; `{flags}` (M-02)
/// lists the registration warnings as sentences with a trailing space, so
/// the body is also correct without warnings.
///
/// Spec: §5.11.7, §5.14
pub fn mail(id: MailId, p: &MailParams<'_>) -> (String, String) {
    let (subject, body) = match id {
        MailId::M01 => (
            format!("{}: Please confirm your email address", p.instance),
            format!(
                "Hello, please confirm your email address for {} with this link: {} \
                 The link is valid for 24 hours. If you did not request this, ignore this email.",
                p.instance, p.link
            ),
        ),
        MailId::M02 => (
            format!("{}: New registration – {}", p.instance, p.club),
            format!(
                "A new club is waiting for approval: {} ({}), {}. {}Review: {}",
                p.club,
                p.slug,
                p.locality,
                flags_text(p.flags),
                p.admin_link
            ),
        ),
        MailId::M03 => (
            format!("{}: Your club is approved", p.instance),
            format!(
                "Your club {} is now approved. In the Fediverse it can be found at {}, on the web \
                 at {}. Log in: {}",
                p.club, p.handle, p.club_url, p.login_link
            ),
        ),
        MailId::M04 => (
            format!("{}: Your registration was rejected", p.instance),
            format!(
                "Your registration for {} was rejected. Reason: {}. If you have questions, please \
                 reply to {}.",
                p.club, p.reason, p.operator_email
            ),
        ),
        MailId::M05 => (
            format!("{}: Your club has been suspended", p.instance),
            format!(
                "Your club {} has been suspended and is no longer publicly visible. Reason: {}. If \
                 you have questions, please reply to {}.",
                p.club, p.reason, p.operator_email
            ),
        ),
        MailId::M06 => (
            format!("{}: Your suspension has been lifted", p.instance),
            format!(
                "The suspension of {} has been lifted. The club is publicly visible again.",
                p.club
            ),
        ),
        MailId::M07 => (
            format!("{}: Reset your password", p.instance),
            format!(
                "You can set a new password with this link: {}. The link is valid for one hour. If \
                 you did not request this, ignore this email; your password remains unchanged.",
                p.link
            ),
        ),
        MailId::M08 => (
            format!("{}: Your password has been changed", p.instance),
            format!(
                "Your password was changed on {}. All other sessions were ended. If this was not \
                 you, reset your password immediately: {}, and write to {}.",
                p.date, p.reset_link, p.operator_email
            ),
        ),
        MailId::M09 => (
            format!("{}: Your email address has been changed", p.instance),
            format!(
                "The email address of your account was changed to {} on {}. If this was not you, \
                 please write immediately to {}.",
                p.new_email, p.date, p.operator_email
            ),
        ),
        MailId::M10 => (
            format!("{}: Your club has been deleted", p.instance),
            format!(
                "Your club {} was deleted on {}. The deletion was announced to the servers in the \
                 Fediverse; copies on other servers cannot be recalled technically.",
                p.club, p.date
            ),
        ),
        MailId::M11 => (
            format!("{}: New reports ({})", p.instance, p.count),
            format!(
                "There are {} new reports: {}. Review: {}",
                p.count, p.list, p.reports_link
            ),
        ),
        MailId::M12 => (
            format!(
                "{}: Registration attempt with your email address",
                p.instance
            ),
            format!(
                "Someone tried to create an account with your email address at {} or to assign it \
                 to another account. Your account remains unchanged. Forgot your password? {}. If \
                 this was not you, you can ignore this email.",
                p.instance, p.reset_link
            ),
        ),
        MailId::M13 => (
            format!("{}: Problem with a feed", p.instance),
            format!(
                "The feed {} could not be processed ({}). Automatic processing is suspended for \
                 now. Check the source: {}",
                p.feed_name, p.error_code, p.feed_source_link
            ),
        ),
        MailId::M14 => (
            format!("{}: Feed reachable again", p.instance),
            format!(
                "The feed {} is reachable again. Automatic processing resumes. Check the entry \
                 list: {}",
                p.feed_name, p.feed_source_link
            ),
        ),
        MailId::M15 => (
            format!("{}: {} feed entries awaiting review", p.instance, p.count),
            format!(
                "{} imported entries are waiting for your review: {}. These entries are not \
                 published until approved.",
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
/// with spaces, with a trailing space – empty when there are no warnings.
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
/// English; an unknown code is passed through.
///
/// Spec: §5.11.7, §5.10.5
pub fn mail_flag(code: &str) -> &str {
    match code {
        "postal_code_outside_region" => "Postal code outside the region",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_complete() {
        assert_eq!(WEEKDAYS.len(), 7);
        assert_eq!(MONTHS.len(), 12);
        assert_eq!(CATEGORY_LABELS.len(), Category::ALL.len());
        for cat in Category::ALL {
            assert!(!category_label(cat).is_empty());
        }
    }
}

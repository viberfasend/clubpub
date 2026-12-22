//! French locale (§5.14): date/place line patterns of §5.4.3
//! (`sam. 12 juin 2027, 14:00–18:00`, `sam. 12 juin 2027 (toute la journée)`),
//! status prefixes (`❌ Annulé`, `⏳ Reporté (initialement: …)`), category
//! labels of §5.9.6, the RSS title date of §5.9.5 (`12 juin 2027 – …`) and the
//! built-in self-declaration of §5.11.1. All French server-generated text
//! lives in this module (and its tests).
//!
//! Spec: §5.14, §5.4.3, §5.9.5, §5.9.6, §5.11.1

use crate::domain::category::Category;

/// Weekday abbreviations, index = `chrono::Weekday::num_days_from_monday()`
/// (0 = Monday).
///
/// Spec: §5.4.3 date/place line
pub const WEEKDAYS: [&str; 7] = ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."];

/// Month abbreviations, index = month − 1.
///
/// Spec: §5.4.3 date/place line
pub const MONTHS: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
    "déc.",
];

/// Suffix after a time of day: none in French.
///
/// Spec: §5.4.3 date/place line
pub const TIME_SUFFIX: &str = "";

/// "toute la journée" marker for all-day events.
///
/// Spec: §5.4.3 date/place line
pub const ALL_DAY: &str = "toute la journée";

/// Status prefix of a cancelled event.
///
/// Spec: §5.4.3 status prefixes
pub const CANCELLED: &str = "❌ Annulé";

/// Status prefix of a postponed event.
///
/// Spec: §5.4.3 status prefixes
pub const POSTPONED: &str = "⏳ Reporté";

/// "initialement: " before the previous start time of a postponed event.
///
/// Spec: §5.4.3 status prefixes
pub const POSTPONED_WAS: &str = "initialement: ";

/// Category labels in the order of `Category::ALL` (§5.9.6 `fr` column).
///
/// Spec: §5.9.6
pub const CATEGORY_LABELS: [&str; 13] = [
    "Sport",
    "Musique",
    "Culture & théâtre",
    "Pompiers & secours",
    "Social & santé",
    "Nature & environnement",
    "Patrimoine & traditions",
    "Église & foi",
    "Jeunesse & famille",
    "Éducation & science",
    "Loisirs & passions",
    "Politique & action civique",
    "Autre",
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
pub const DECLARATION: &str = "Nous sommes un club. Je suis autorisé à le représenter en ligne. \
     Les informations sont correctes. Le club accepte les conditions d'utilisation, et les \
     coordonnées de contact peuvent être publiées.";

use crate::mail::{MailId, MailParams};

/// Subject and body of a mail of §5.11.7 in French. The body ends with the
/// signature `– {instance}\n{web.base_url}`; `{flags}` (M-02) lists the
/// registration warnings as sentences with a trailing space, so the body is
/// also correct without warnings.
///
/// Spec: §5.11.7, §5.14
pub fn mail(id: MailId, p: &MailParams<'_>) -> (String, String) {
    let (subject, body) = match id {
        MailId::M01 => (
            format!("{}: Veuillez confirmer votre adresse e-mail", p.instance),
            format!(
                "Bonjour, veuillez confirmer votre adresse e-mail pour {} avec ce lien : {}. \
                 Le lien est valide pendant 24 heures. Si vous ne vous êtes pas inscrit, ignorez \
                 cet e-mail.",
                p.instance, p.link
            ),
        ),
        MailId::M02 => (
            format!("{}: Nouvelle inscription – {}", p.instance, p.club),
            format!(
                "Un nouveau club attend une approbation : {} ({}), {}. {}Vérification : {}",
                p.club,
                p.slug,
                p.locality,
                flags_text(p.flags),
                p.admin_link
            ),
        ),
        MailId::M03 => (
            format!("{}: Votre club est approuvé", p.instance),
            format!(
                "Votre club {} est maintenant approuvé. Sur le Fediverse, on le trouve à {}, sur \
                 le web à {}. Connexion : {}",
                p.club, p.handle, p.club_url, p.login_link
            ),
        ),
        MailId::M04 => (
            format!("{}: Votre inscription a été refusée", p.instance),
            format!(
                "Votre inscription pour {} a été refusée. Motif : {}. Si vous avez des questions, \
                 veuillez répondre à {}.",
                p.club, p.reason, p.operator_email
            ),
        ),
        MailId::M05 => (
            format!("{}: Votre club a été suspendu", p.instance),
            format!(
                "Votre club {} a été suspendu et n'est plus publiquement visible. Motif : {}. Si \
                 vous avez des questions, veuillez répondre à {}.",
                p.club, p.reason, p.operator_email
            ),
        ),
        MailId::M06 => (
            format!("{}: Votre suspension a été levée", p.instance),
            format!(
                "La suspension de {} a été levée. Le club est à nouveau publiquement visible.",
                p.club
            ),
        ),
        MailId::M07 => (
            format!("{}: Réinitialisez votre mot de passe", p.instance),
            format!(
                "Vous pouvez définir un nouveau mot de passe avec ce lien : {}. Le lien est \
                 valide pendant une heure. Si vous n'avez pas demandé cela, ignorez cet e-mail ; \
                 votre mot de passe reste inchangé.",
                p.link
            ),
        ),
        MailId::M08 => (
            format!("{}: Votre mot de passe a été modifié", p.instance),
            format!(
                "Votre mot de passe a été modifié le {}. Toutes les autres sessions ont été \
                 fermées. Si ce n'était pas vous, réinitialisez votre mot de passe immédiatement : \
                 {}, et écrivez à {}.",
                p.date, p.reset_link, p.operator_email
            ),
        ),
        MailId::M09 => (
            format!("{}: Votre adresse e-mail a été modifiée", p.instance),
            format!(
                "L'adresse e-mail de votre compte a été modifiée en {} le {}. Si ce n'était pas \
                 vous, veuillez écrire immédiatement à {}.",
                p.new_email, p.date, p.operator_email
            ),
        ),
        MailId::M10 => (
            format!("{}: Votre club a été supprimé", p.instance),
            format!(
                "Votre club {} a été supprimé le {}. La suppression a été annoncée aux serveurs \
                 du Fediverse ; les copies sur d'autres serveurs ne peuvent pas être retirées \
                 techniquement.",
                p.club, p.date
            ),
        ),
        MailId::M11 => (
            format!("{}: Nouveaux signalements ({})", p.instance, p.count),
            format!(
                "Il y a {} nouveaux signalements : {}. Vérification : {}",
                p.count, p.list, p.reports_link
            ),
        ),
        MailId::M12 => (
            format!(
                "{}: Tentative d'inscription avec votre adresse e-mail",
                p.instance
            ),
            format!(
                "Quelqu'un a tenté de créer un compte avec votre adresse e-mail sur {} ou de \
                 l'attribuer à un autre compte. Votre compte reste inchangé. Mot de passe \
                 oublié ? {}. Si ce n'était pas vous, vous pouvez ignorer cet e-mail.",
                p.instance, p.reset_link
            ),
        ),
        MailId::M13 => (
            format!("{}: Problème avec un flux", p.instance),
            format!(
                "Le flux {} n'a pas pu être traité ({}). Le traitement automatique est suspendu \
                 pour le moment. Vérifiez la source : {}",
                p.feed_name, p.error_code, p.feed_source_link
            ),
        ),
        MailId::M14 => (
            format!("{}: Flux de nouveau accessible", p.instance),
            format!(
                "Le flux {} est de nouveau accessible. Le traitement automatique reprend. \
                 Vérifiez la liste des entrées : {}",
                p.feed_name, p.feed_source_link
            ),
        ),
        MailId::M15 => (
            format!(
                "{}: {} entrées de flux en attente de vérification",
                p.instance, p.count
            ),
            format!(
                "{} entrées importées attendent votre vérification : {}. Ces entrées ne sont pas \
                 publiées avant approbation.",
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
/// French; an unknown code is passed through.
///
/// Spec: §5.11.7, §5.10.5
pub fn mail_flag(code: &str) -> &str {
    match code {
        "postal_code_outside_region" => "Code postal en dehors de la région",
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

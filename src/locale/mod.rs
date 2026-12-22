//! Bundled locales (spec §5.14, ADR 0017): one module per language (`en`,
//! `de`), selected by `[instance] language`. A locale holds every
//! server-generated text: weekday/month names, the date/place line patterns
//! and status prefixes of §5.4.3, category labels (§5.9.6), the RSS title
//! date (§5.9.5) and the built-in self-declaration (§5.11.1). Locales format
//! dates themselves (no system locale), so output is deterministic. Adding a
//! language means adding a locale module and its tests.
//!
//! Spec: §5.14, §5.4.3, §5.9.5, §5.9.6, §5.11.1

pub mod de;
pub mod en;
pub mod fr;

/// A bundled locale, selected by `[instance] language` (default `en`).
/// An unknown value is a configuration error (§5.14).
///
/// Spec: §5.14, §5.7.2
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Locale {
    /// English (default).
    #[default]
    En,
    /// German (Saarland pilot).
    De,
    /// French.
    Fr,
}

impl Locale {
    /// BCP 47 tag of the locale: `en`, `de` or `fr` (used for `contentMap`
    /// keys, `inLanguage`, RSS `language`, the iCal `PRODID`).
    ///
    /// Spec: §5.14, §5.4.3, §5.9.4, §5.9.5
    pub fn tag(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::De => "de",
            Locale::Fr => "fr",
        }
    }

    /// Parses a language tag; `None` for an unknown language (§5.14:
    /// configuration error).
    ///
    /// Spec: §5.14, §5.7.2
    pub fn from_tag(tag: &str) -> Option<Locale> {
        match tag {
            "en" => Some(Locale::En),
            "de" => Some(Locale::De),
            "fr" => Some(Locale::Fr),
            _ => None,
        }
    }

    /// All bundled locales.
    ///
    /// Spec: §5.14
    pub const ALL: [Locale; 3] = [Locale::En, Locale::De, Locale::Fr];

    /// Weekday abbreviation (`num_days_from_monday`: 0 = Monday).
    ///
    /// Spec: §5.4.3 date/place line
    pub fn weekday_abbr(self, num_days_from_monday: u32) -> &'static str {
        let table = match self {
            Locale::En => en::WEEKDAYS,
            Locale::De => de::WEEKDAYS,
            Locale::Fr => fr::WEEKDAYS,
        };
        table[(num_days_from_monday as usize) % 7]
    }

    /// Full local date: `Sa, 12.06.2027` (de) / `Sat, 12 Jun 2027` (en) /
    /// `sam. 12 juin 2027` (fr).
    ///
    /// Spec: §5.4.3 date/place line
    pub fn fmt_date(self, weekday: u32, day: u32, month: u32, year: i32) -> String {
        match self {
            Locale::En => format!(
                "{}, {} {} {}",
                self.weekday_abbr(weekday),
                day,
                en::MONTHS[((month as usize).saturating_sub(1)) % 12],
                year
            ),
            Locale::De => format!(
                "{}, {:02}.{:02}.{}",
                self.weekday_abbr(weekday),
                day,
                month,
                year
            ),
            Locale::Fr => format!(
                "{} {} {} {}",
                self.weekday_abbr(weekday),
                day,
                fr::MONTHS[((month as usize).saturating_sub(1)) % 12],
                year
            ),
        }
    }

    /// Local date without year, first date of a range: `Sa, 12.06.` (de) /
    /// `Sat, 12 Jun` (en) / `sam. 12 juin` (fr).
    ///
    /// Spec: §5.4.3 date/place line (several days)
    pub fn fmt_date_short(self, weekday: u32, day: u32, month: u32) -> String {
        match self {
            Locale::En => format!(
                "{}, {} {}",
                self.weekday_abbr(weekday),
                day,
                en::MONTHS[((month as usize).saturating_sub(1)) % 12]
            ),
            Locale::De => format!("{}, {:02}.{:02}.", self.weekday_abbr(weekday), day, month),
            Locale::Fr => format!(
                "{} {} {}",
                self.weekday_abbr(weekday),
                day,
                fr::MONTHS[((month as usize).saturating_sub(1)) % 12]
            ),
        }
    }

    /// Local time: `14:00`.
    ///
    /// Spec: §5.4.3 date/place line
    pub fn fmt_time(self, hour: u32, minute: u32) -> String {
        format!("{hour:02}:{minute:02}")
    }

    /// Suffix after a time of day (de only).
    ///
    /// Spec: §5.4.3 date/place line
    pub fn time_suffix(self) -> &'static str {
        match self {
            Locale::En => en::TIME_SUFFIX,
            Locale::De => de::TIME_SUFFIX,
            Locale::Fr => fr::TIME_SUFFIX,
        }
    }

    /// The all-day marker for all-day events (per locale).
    ///
    /// Spec: §5.4.3 date/place line
    pub fn all_day_label(self) -> &'static str {
        match self {
            Locale::En => en::ALL_DAY,
            Locale::De => de::ALL_DAY,
            Locale::Fr => fr::ALL_DAY,
        }
    }

    /// Status prefix of a cancelled event.
    ///
    /// Spec: §5.4.3 status prefixes
    pub fn cancelled_prefix(self) -> &'static str {
        match self {
            Locale::En => en::CANCELLED,
            Locale::De => de::CANCELLED,
            Locale::Fr => fr::CANCELLED,
        }
    }

    /// Status prefix of a postponed event.
    ///
    /// Spec: §5.4.3 status prefixes
    pub fn postponed_prefix(self) -> &'static str {
        match self {
            Locale::En => en::POSTPONED,
            Locale::De => de::POSTPONED,
            Locale::Fr => fr::POSTPONED,
        }
    }

    /// "was: " / "bisher: " / "initialement: " before the previous start of
    /// a postponed event.
    ///
    /// Spec: §5.4.3 status prefixes
    pub fn postponed_was(self) -> &'static str {
        match self {
            Locale::En => en::POSTPONED_WAS,
            Locale::De => de::POSTPONED_WAS,
            Locale::Fr => fr::POSTPONED_WAS,
        }
    }

    /// Date part of an RSS item title: `12.06.2027` (de) / `12 Jun 2027`
    /// (en) / `12 juin 2027` (fr), then ` – ` and the name (§5.9.5).
    ///
    /// Spec: §5.9.5
    pub fn rss_title_date(self, day: u32, month: u32, year: i32) -> String {
        match self {
            Locale::En => format!(
                "{} {} {}",
                day,
                en::MONTHS[((month as usize).saturating_sub(1)) % 12],
                year
            ),
            Locale::De => format!("{:02}.{:02}.{}", day, month, year),
            Locale::Fr => format!(
                "{} {} {}",
                day,
                fr::MONTHS[((month as usize).saturating_sub(1)) % 12],
                year
            ),
        }
    }

    /// Label of a category in this locale (§5.9.6 table).
    ///
    /// Spec: §5.9.6
    pub fn category_label(self, category: crate::domain::category::Category) -> &'static str {
        match self {
            Locale::En => en::category_label(category),
            Locale::De => de::category_label(category),
            Locale::Fr => fr::category_label(category),
        }
    }

    /// Built-in self-declaration text of this locale, used when `[legal]
    /// declaration_path` has no file (§5.11.1).
    ///
    /// Spec: §5.11.1
    pub fn declaration(self) -> &'static str {
        match self {
            Locale::En => en::DECLARATION,
            Locale::De => de::DECLARATION,
            Locale::Fr => fr::DECLARATION,
        }
    }

    /// Subject and body of a mail of §5.11.7 in this locale (the `de` texts
    /// of the spec, `en` with the same placeholders and structure). The body
    /// ends with the signature `– {instance}\n{web.base_url}`; links come
    /// from `[web]` (§5.7.2), never hard-coded paths.
    ///
    /// Spec: §5.11.7, §5.14
    pub fn mail(
        self,
        id: crate::mail::MailId,
        p: &crate::mail::MailParams<'_>,
    ) -> (String, String) {
        match self {
            Locale::En => en::mail(id, p),
            Locale::De => de::mail(id, p),
            Locale::Fr => fr::mail(id, p),
        }
    }

    /// Local date of a mail body (`{date}` of M-08, M-09, M-10) in the
    /// given IANA time zone, formatted by the locale itself (§5.14: locales
    /// format dates, no system locale). Unknown time zones fall back to
    /// UTC.
    ///
    /// Spec: §5.11.7, §5.14
    pub fn mail_date(self, at: chrono::DateTime<chrono::Utc>, tz: &str) -> String {
        let tz: chrono_tz::Tz = tz.parse().unwrap_or(chrono_tz::Tz::UTC);
        let local = at.with_timezone(&tz);
        use chrono::Datelike as _;
        self.fmt_date(
            local.weekday().num_days_from_monday(),
            local.day(),
            local.month(),
            local.year(),
        )
    }

    /// Label of a registration warning code (M-02 `{flags}`, §5.10.5
    /// `AdminClub.flags`) in this locale; an unknown code is passed through.
    ///
    /// Spec: §5.11.7, §5.10.5
    pub fn mail_flag(self, code: &str) -> &str {
        match self {
            Locale::En => en::mail_flag(code),
            Locale::De => de::mail_flag(code),
            Locale::Fr => fr::mail_flag(code),
        }
    }
}

impl std::fmt::Display for Locale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.tag())
    }
}

impl<'de> serde::Deserialize<'de> for Locale {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tag = String::deserialize(deserializer)?;
        Locale::from_tag(&tag).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown [instance] language {tag:?}: bundled locales are en, de, fr (§5.14)"
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_roundtrip() {
        for locale in Locale::ALL {
            assert_eq!(Locale::from_tag(locale.tag()), Some(locale));
        }
        assert_eq!(Locale::from_tag("it"), None);
        assert_eq!(Locale::default(), Locale::En);
    }
}

#[cfg(test)]
mod mail_tests {
    use super::*;
    use crate::mail::{MailId, MailParams};

    /// Placeholders filled as the `[web]` templates of the German pilot
    /// would (§5.7.2); links never contain hard-coded paths.
    fn params() -> MailParams<'static> {
        MailParams {
            instance: "Vereine im Saarland",
            web_base_url: "https://vereine.example".to_owned(),
            link: "https://vereine.example/registrieren/bestaetigen?token=abc",
            club: "TV Musterdorf 1890 e.V.",
            slug: "tv-musterdorf",
            locality: "Musterdorf",
            flags: &["postal_code_outside_region"],
            admin_link: "https://vereine.example/admin/vereine/7",
            handle: "@tv-musterdorf@vereine.example",
            club_url: "https://vereine.example/verein/tv-musterdorf",
            login_link: "https://vereine.example/anmelden",
            reason: "kein echtes Registergericht",
            operator_email: "admin@vereine.example".to_owned(),
            date: "Sa, 12.06.2027",
            reset_link: "https://vereine.example/passwort-zuruecksetzen?token=xyz",
            new_email: "neue@example.de",
            count: 2,
            list: "tv-musterdorf, Sommerfest",
            reports_link: "https://vereine.example/admin/meldungen",
            feed_name: "tv.example",
            error_code: "feed_fetch_failed",
            feed_source_link: "https://vereine.example/club/feeds/abc",
            feed_review_link: "https://vereine.example/club/feed-items",
        }
    }

    /// Spec: §5.11.7 – every template exists in every locale, the subject
    /// is filled, no placeholder is left over and the body ends with the
    /// signature `– {instance}\n{web.base_url}`.
    #[test]
    fn every_mail_template_is_filled_and_signed() {
        let p = params();
        for locale in Locale::ALL {
            for id in MailId::ALL {
                let (subject, body) = locale.mail(id, &p);
                assert!(!subject.is_empty(), "{id:?} {locale} subject");
                assert!(
                    subject.starts_with("Vereine im Saarland: "),
                    "{id:?} {locale} subject names the instance: {subject}"
                );
                assert!(!subject.contains('{'), "{id:?} {locale} {subject}");
                assert!(!body.contains('{'), "{id:?} {locale} {body}");
                assert!(
                    body.ends_with("\n\n– Vereine im Saarland\nhttps://vereine.example"),
                    "{id:?} {locale} signature: {body}"
                );
            }
        }
    }

    /// Spec: §5.11.7 – the German subjects and bodies are the spec texts
    /// (formal „Sie“), the English ones carry the same placeholders.
    #[test]
    fn german_templates_match_the_spec_texts() {
        let p = params();
        let de = |id| Locale::De.mail(id, &p);
        assert_eq!(
            de(MailId::M01).0,
            "Vereine im Saarland: Bitte E-Mail-Adresse bestätigen"
        );
        assert!(
            de(MailId::M01).1.starts_with(
                "Guten Tag, bitte bestätigen Sie Ihre E-Mail-Adresse für Vereine im Saarland mit \
                 diesem Link: https://vereine.example/registrieren/bestaetigen?token=abc. Der Link \
                 ist 24 Stunden gültig."
            ),
            "M-01 body"
        );
        assert_eq!(
            de(MailId::M05).0,
            "Vereine im Saarland: Ihr Verein wurde gesperrt"
        );
        assert!(
            de(MailId::M05).1.starts_with(
                "Ihr Verein TV Musterdorf 1890 e.V. wurde gesperrt und ist nicht mehr öffentlich \
                 sichtbar. Begründung: kein echtes Registergericht. Bei Fragen antworten Sie bitte \
                 an admin@vereine.example."
            ),
            "M-05 body"
        );
        assert_eq!(de(MailId::M11).0, "Vereine im Saarland: Neue Meldungen (2)");
        // M-08/M-09/M-10 carry the date, M-09 the new address.
        assert!(de(MailId::M08).1.contains("am Sa, 12.06.2027 geändert"));
        assert!(de(MailId::M09).1.contains("auf neue@example.de geändert"));
        assert!(de(MailId::M10).1.contains("am Sa, 12.06.2027 gelöscht"));
        // M-02 lists the warning and the admin link; without warnings the
        // body stays correct.
        assert!(
            de(MailId::M02).1.contains(
                "Musterdorf. Postleitzahl außerhalb der Region. Prüfen: \
                 https://vereine.example/admin/vereine/7"
            ),
            "M-02 body with flags"
        );
        let mut no_flags = params();
        no_flags.flags = &[];
        let (_, body) = Locale::De.mail(MailId::M02, &no_flags);
        assert!(
            body.contains("Musterdorf. Prüfen: https://vereine.example/admin/vereine/7"),
            "M-02 body without flags: {body}"
        );
        // English carries the same placeholders and structure.
        let (subject, body) = Locale::En.mail(MailId::M12, &p);
        assert_eq!(
            subject,
            "Vereine im Saarland: Registration attempt with your email address"
        );
        assert!(
            body.contains("https://vereine.example/passwort-zuruecksetzen?token=xyz"),
            "M-12 en reset link"
        );
        // M-13 to M-15 are the spec texts; {feed_name} is the host name only.
        assert_eq!(
            de(MailId::M13).0,
            "Vereine im Saarland: Problem mit einem Feed"
        );
        assert_eq!(
            de(MailId::M13).1,
            "Der Feed tv.example konnte nicht verarbeitet werden (feed_fetch_failed). Die \
             automatische Verarbeitung ist vorerst unterbrochen. Prüfen Sie die Quelle: \
             https://vereine.example/club/feeds/abc\n\n– Vereine im Saarland\nhttps://vereine.example"
        );
        assert_eq!(
            de(MailId::M14).0,
            "Vereine im Saarland: Feed wieder erreichbar"
        );
        assert!(de(MailId::M14).1.starts_with(
            "Der Feed tv.example ist wieder erreichbar. Die automatische Verarbeitung wird \
             fortgesetzt. Prüfen Sie die Eintragsliste: https://vereine.example/club/feeds/abc"
        ));
        assert_eq!(
            de(MailId::M15).0,
            "Vereine im Saarland: 2 Feed-Einträge zur Prüfung"
        );
        assert!(de(MailId::M15).1.starts_with(
            "2 importierte Einträge warten auf Ihre Prüfung: \
             https://vereine.example/club/feed-items. Diese Einträge werden bis zur Freigabe \
             nicht veröffentlicht."
        ));
    }

    /// Spec: §5.11.7, §5.14 – `{date}` is formatted by the locale in the
    /// instance time zone.
    #[test]
    fn mail_date_is_locale_and_timezone_formatted() {
        let at = chrono::DateTime::parse_from_rfc3339("2027-06-12T15:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(
            Locale::De.mail_date(at, "Europe/Berlin"),
            "Sa, 12.06.2027",
            "17:00 local, same day"
        );
        assert_eq!(
            Locale::En.mail_date(at, "Europe/Berlin"),
            "Sat, 12 Jun 2027"
        );
        assert_eq!(
            Locale::En.mail_date(at, "UTC"),
            "Sat, 12 Jun 2027",
            "UTC fallback for an unknown zone"
        );
    }
}

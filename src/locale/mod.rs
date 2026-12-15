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
}

impl Locale {
    /// BCP 47 tag of the locale: `en` or `de` (used for `contentMap` keys,
    /// `inLanguage`, RSS `language`, the iCal `PRODID`).
    ///
    /// Spec: §5.14, §5.4.3, §5.9.4, §5.9.5
    pub fn tag(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::De => "de",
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
            _ => None,
        }
    }

    /// All bundled locales.
    ///
    /// Spec: §5.14
    pub const ALL: [Locale; 2] = [Locale::En, Locale::De];

    /// Weekday abbreviation (`num_days_from_monday`: 0 = Monday).
    ///
    /// Spec: §5.4.3 date/place line
    pub fn weekday_abbr(self, num_days_from_monday: u32) -> &'static str {
        let table = match self {
            Locale::En => en::WEEKDAYS,
            Locale::De => de::WEEKDAYS,
        };
        table[(num_days_from_monday as usize) % 7]
    }

    /// Full local date: `Sa, 12.06.2027` (de) / `Sat, 12 Jun 2027` (en).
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
        }
    }

    /// Local date without year, first date of a range: `Sa, 12.06.` (de) /
    /// `Sat, 12 Jun` (en).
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
        }
    }

    /// The all-day marker for all-day events (per locale).
    ///
    /// Spec: §5.4.3 date/place line
    pub fn all_day_label(self) -> &'static str {
        match self {
            Locale::En => en::ALL_DAY,
            Locale::De => de::ALL_DAY,
        }
    }

    /// Status prefix of a cancelled event.
    ///
    /// Spec: §5.4.3 status prefixes
    pub fn cancelled_prefix(self) -> &'static str {
        match self {
            Locale::En => en::CANCELLED,
            Locale::De => de::CANCELLED,
        }
    }

    /// Status prefix of a postponed event.
    ///
    /// Spec: §5.4.3 status prefixes
    pub fn postponed_prefix(self) -> &'static str {
        match self {
            Locale::En => en::POSTPONED,
            Locale::De => de::POSTPONED,
        }
    }

    /// "was: " / "bisher: " before the previous start of a postponed event.
    ///
    /// Spec: §5.4.3 status prefixes
    pub fn postponed_was(self) -> &'static str {
        match self {
            Locale::En => en::POSTPONED_WAS,
            Locale::De => de::POSTPONED_WAS,
        }
    }

    /// Date part of an RSS item title: `12.06.2027` (de) / `12 Jun 2027`
    /// (en), then ` – ` and the name (§5.9.5).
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
        }
    }

    /// Label of a category in this locale (§5.9.6 table).
    ///
    /// Spec: §5.9.6
    pub fn category_label(self, category: crate::domain::category::Category) -> &'static str {
        match self {
            Locale::En => en::category_label(category),
            Locale::De => de::category_label(category),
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
                "unknown [instance] language {tag:?}: bundled locales are en, de (§5.14)"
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
        assert_eq!(Locale::from_tag("fr"), None);
        assert_eq!(Locale::default(), Locale::En);
    }
}

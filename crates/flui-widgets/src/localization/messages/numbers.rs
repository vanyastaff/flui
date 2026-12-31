//! How a message writes a number and selects a plural form (ADR-0550 §6):
//! the formatting locale and its region, the digits, the formatters a scope
//! keeps, and the plural rules of a pack's plural row.

use fixed_decimal::{Decimal, Sign, UnsignedDecimal};
use flui_platform::{Locale, RegionalFormats};
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_decimal::preferences::NumberingSystem as IcuNumbering;
use icu_decimal::{DecimalFormatter, DecimalFormatterPreferences};
use icu_locale_core::extensions::unicode::Value as UnicodeValue;
use icu_locale_core::subtags::{Language, Region, Script, Subtag};
use icu_locale_core::{DataLocale, LanguageIdentifier};
use icu_locale_fallback::{LocaleFallbackConfig, LocaleFallbacker};
use icu_plurals::{PluralCategory, PluralRules};

use super::message::Integer;

/// A locale as its three subtags, the form ICU4X is given (never a tag to
/// parse): a subtag ICU4X's type refuses is left out, and a refused
/// language is the root's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Parts {
    pub(crate) language: Language,
    pub(crate) script: Option<Script>,
    pub(crate) region: Option<Region>,
}

impl Parts {
    /// The parts of a tag in the spelling of a pack's (language, script,
    /// region, each but the first optional).
    pub(crate) fn of_tag(tag: &str) -> Self {
        let mut subtags = tag.split('-');
        let language = subtags
            .next()
            .and_then(|language| Language::try_from_str(language).ok())
            .unwrap_or(Language::UNKNOWN);
        let mut script = None;
        let mut region = None;
        for subtag in subtags {
            if subtag.len() == 4 {
                script = Script::try_from_str(subtag).ok();
            } else {
                region = Region::try_from_str(subtag).ok();
            }
        }
        Self {
            language,
            script,
            region,
        }
    }

    /// The parts of a locale; a language ICU4X refuses (a private-use or
    /// grandfathered tag) gives `None`.
    pub(crate) fn of_locale(locale: &Locale) -> Option<Self> {
        let language = Language::try_from_str(locale.language()).ok()?;
        Some(Self {
            language,
            script: locale
                .script()
                .and_then(|script| Script::try_from_str(script).ok()),
            region: locale
                .country()
                .and_then(|region| Region::try_from_str(region).ok()),
        })
    }

    pub(crate) fn data_locale(self) -> DataLocale {
        DataLocale::from((self.language, self.script, self.region))
    }

    fn identifier(self) -> LanguageIdentifier {
        let mut identifier = LanguageIdentifier::UNKNOWN;
        identifier.language = self.language;
        identifier.script = self.script;
        identifier.region = self.region;
        identifier
    }
}

/// The first locale of the CLDR chain of `parts`: the fallbacker normalizes
/// a locale before its first step and drops a script the language and
/// region imply, so a pack's place is that step and not its tag
/// (ADR-0550 §5).
pub(crate) fn place(parts: Parts) -> DataLocale {
    let fallbacker = LocaleFallbacker::new().for_config(LocaleFallbackConfig::default());
    *fallbacker.fallback_for(parts.data_locale()).get()
}

/// The last step before the root of the chain of `parts`.
fn last_before_root(parts: Parts) -> DataLocale {
    let fallbacker = LocaleFallbacker::new().for_config(LocaleFallbackConfig::default());
    let mut chain = fallbacker.fallback_for(parts.data_locale());
    let mut last = *chain.get();
    loop {
        chain.step();
        let step = *chain.get();
        if step == DataLocale::default() {
            return last;
        }
        last = step;
    }
}

/// What decides a number's formatter, compared by value (ADR-0550 §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FormatterKey {
    pub(crate) parts: Parts,
    pub(crate) region: Option<Region>,
    pub(crate) numbering: Option<Subtag>,
    pub(crate) grouping: u8,
}

/// The application's `nu` and `rg` keywords on a scope's locale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Keywords {
    pub(crate) numbering: Option<Subtag>,
    pub(crate) region: Option<Region>,
}

impl Keywords {
    pub(crate) fn of(locale: &Locale) -> Self {
        Self {
            numbering: locale
                .unicode_keyword("nu")
                .and_then(|value| Subtag::try_from_str(value).ok()),
            region: locale
                .unicode_keyword("rg")
                .and_then(flui_platform::RegionOverride::from_unicode_value)
                .and_then(|region| Region::try_from_str(region.code()).ok()),
        }
    }
}

/// The key of the formatter for a number of a message whose formatting
/// locale is `parts`: the region in force replaces the locale's own where
/// CLDR keeps the pair in the locale's script, and the digits are the
/// application's keyword or the reader's.
pub(crate) fn formatter_key(
    parts: Parts,
    keywords: Keywords,
    formats: &RegionalFormats,
    preferred: &[Locale],
    grouping: u8,
) -> FormatterKey {
    let user_region = keywords.region.or_else(|| {
        formats
            .number_region(parts.language.as_str(), preferred)
            .and_then(|region| Region::try_from_str(region.code()).ok())
    });
    let mut formatting = parts;
    if let Some(region) = user_region
        && Some(region) != parts.region
    {
        let candidate = Parts {
            region: Some(region),
            ..parts
        };
        if last_before_root(candidate) == last_before_root(parts) {
            formatting = candidate;
        }
    }
    let numbering = keywords.numbering.or_else(|| {
        formats
            .numbering()
            .and_then(|numbering| Subtag::try_from_str(numbering.unicode_value()).ok())
    });
    FormatterKey {
        parts: formatting,
        region: formatting.region,
        numbering,
        grouping,
    }
}

/// Build the formatter `key` names. The compiled data holds the root every
/// chain ends in, so this fails for no locale.
pub(crate) fn formatter(key: FormatterKey) -> DecimalFormatter {
    let identifier = key.parts.identifier();
    let mut preferences = DecimalFormatterPreferences::from(&identifier);
    preferences.numbering_system = key
        .numbering
        .and_then(|subtag| IcuNumbering::try_from(&UnicodeValue::from_subtag(Some(subtag))).ok());
    let mut options = DecimalFormatterOptions::default();
    options.grouping_strategy = Some(match key.grouping {
        1 => GroupingStrategy::Always,
        2 => GroupingStrategy::Never,
        3 => GroupingStrategy::Min2,
        _ => GroupingStrategy::Auto,
    });
    DecimalFormatter::try_new(preferences, options)
        .or_else(|_| {
            let mut root = DecimalFormatterPreferences::from(&LanguageIdentifier::UNKNOWN);
            root.numbering_system = preferences.numbering_system;
            DecimalFormatter::try_new(root, options)
        })
        .expect("BUG: the compiled CLDR data holds the root locale")
}

/// Write `value` with `formatter`.
pub(crate) fn write_integer(formatter: &DecimalFormatter, value: Integer, out: &mut String) {
    use std::fmt::Write as _;
    let sign = if value.is_negative() {
        Sign::Negative
    } else {
        Sign::None
    };
    let decimal = Decimal::new(sign, UnsignedDecimal::from(value.magnitude()));
    // Writing into a `String` cannot fail.
    let _ = write!(out, "{}", formatter.format(&decimal));
}

/// The cardinal and ordinal rules of a plural locale.
pub(crate) struct PluralPair {
    pub(crate) locale: &'static str,
    cardinal: Option<PluralRules>,
    ordinal: Option<PluralRules>,
}

impl PluralPair {
    pub(crate) fn new(locale: &'static str) -> Self {
        Self {
            locale,
            cardinal: None,
            ordinal: None,
        }
    }

    /// The category of `magnitude` (plural rules read the absolute value)
    /// by the cardinal or ordinal rules, as the index the pack's keys use.
    pub(crate) fn category(&mut self, ordinal: bool, magnitude: u64) -> u32 {
        let locale = self.locale;
        let rules = if ordinal {
            self.ordinal.get_or_insert_with(|| rules(locale, true))
        } else {
            self.cardinal.get_or_insert_with(|| rules(locale, false))
        };
        match rules.category_for(magnitude) {
            PluralCategory::Zero => 0,
            PluralCategory::One => 1,
            PluralCategory::Two => 2,
            PluralCategory::Few => 3,
            PluralCategory::Many => 4,
            PluralCategory::Other => 5,
        }
    }
}

/// The rules of a plural locale, built from its language, script and region
/// and from nothing else (ADR-0550 §3, §6).
fn rules(locale: &str, ordinal: bool) -> PluralRules {
    let identifier = Parts::of_tag(locale).identifier();
    let preferences = (&identifier).into();
    let built = if ordinal {
        PluralRules::try_new_ordinal(preferences)
    } else {
        PluralRules::try_new_cardinal(preferences)
    };
    built
        .or_else(|_| {
            let root = (&LanguageIdentifier::UNKNOWN).into();
            if ordinal {
                PluralRules::try_new_ordinal(root)
            } else {
                PluralRules::try_new_cardinal(root)
            }
        })
        .expect("BUG: the compiled CLDR data holds the root locale")
}

/// The formatters a scope keeps: eight, a ninth key replacing the one used
/// longest ago.
pub(crate) struct FormatterSlots {
    slots: Vec<(FormatterKey, DecimalFormatter, u64)>,
    clock: u64,
}

/// How many formatters a scope keeps.
pub(crate) const FORMATTER_SLOTS: usize = 8;

impl FormatterSlots {
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::with_capacity(FORMATTER_SLOTS),
            clock: 0,
        }
    }

    /// The formatter of `key`, built on a miss.
    pub(crate) fn get(&mut self, key: FormatterKey) -> &DecimalFormatter {
        self.clock += 1;
        let clock = self.clock;
        if let Some(at) = self.slots.iter().position(|(slot, _, _)| *slot == key) {
            self.slots[at].2 = clock;
            return &self.slots[at].1;
        }
        let built = formatter(key);
        let at = if self.slots.len() < FORMATTER_SLOTS {
            self.slots.push((key, built, clock));
            self.slots.len() - 1
        } else {
            let oldest = self
                .slots
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, _, used))| *used)
                .map_or(0, |(at, _)| at);
            self.slots[oldest] = (key, built, clock);
            oldest
        };
        &self.slots[at].1
    }

    #[cfg(test)]
    fn holds(&self, key: FormatterKey) -> bool {
        self.slots.iter().any(|(slot, _, _)| *slot == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(region: &str) -> FormatterKey {
        let parts = Parts::of_tag(&format!("en-{region}"));
        FormatterKey {
            parts,
            region: parts.region,
            numbering: None,
            grouping: 0,
        }
    }

    #[test]
    fn a_ninth_formatter_replaces_the_one_used_longest_ago() {
        let mut slots = FormatterSlots::new();
        let regions = ["US", "GB", "IN", "DE", "CH", "AU", "CA", "NZ"];
        for region in regions {
            slots.get(key(region));
        }
        // `US` is used again, so `GB` is the one used longest ago.
        slots.get(key("US"));
        slots.get(key("ZA"));
        assert!(!slots.holds(key("GB")));
        assert!(slots.holds(key("US")));
        assert!(slots.holds(key("IN")), "the one used just before stays");
        assert!(slots.holds(key("ZA")));
        assert_eq!(slots.slots.len(), FORMATTER_SLOTS);
    }
}

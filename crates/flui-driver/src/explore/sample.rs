//! Which values an exploration gives an operation that takes arguments.
//!
//! A step keeps a [`Sample`], a place among the values an argument takes, and not the value there: a stock
//! that fell from 12 to 9 has another greatest value and the same step.

use std::collections::BTreeMap;

use flui_protocol::arguments::{ArgumentForm, ArgumentKind, ArgumentValue, Finite, Whole};

/// Samples of the arguments of one operation, by their names. The others are left as the application filled
/// them.
pub type Samples = BTreeMap<String, Sample>;

/// A place among the values an argument takes, which is a value once what the argument takes is read.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Sample {
    /// `null`, for one the application goes without.
    Null,
    /// The least number, the shortest text, the first choice, `false`.
    Least,
    /// The greatest number, the longest text, the last choice, `true`.
    Most,
    /// So far from the least to the greatest, in steps of which there are 256, and a short plain text.
    Between(u8),
    /// A text of letters written right to left, marks that join the letter before them and a figure of
    /// several joined ones.
    NotAscii,
}

/// Every kind of sample, the ones that find the most first: one that comes to the value of another before it
/// is left out.
const SAMPLES: [Sample; 5] = [
    Sample::Null,
    Sample::Least,
    Sample::Most,
    Sample::MIDDLE,
    Sample::NotAscii,
];

/// The greatest number tried of a field that has no bound: one that an `f32` holds.
const VAST: f64 = f32::MAX as f64;

/// How far from its one bound, or from zero, a number between the ends lies at most.
const NEAR: f64 = 1000.0;

const PLAIN: &str = "hello";
const LONG: &str = "a long text that goes on, word after word after word, ";
const NOT_ASCII: &str =
    "\u{5E9}\u{5DC}\u{5D5}\u{5DD} e\u{301} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} ";

impl Sample {
    /// Halfway between the ends.
    pub(super) const MIDDLE: Self = Self::Between(128);

    /// The samples worth trying of what `form` takes: those that come to values of their own, other than the one
    /// it is filled with.
    pub(super) fn all_of(form: &ArgumentForm) -> Vec<Self> {
        let mut values = vec![form.default.clone()];
        let mut samples = Vec::new();
        for sample in SAMPLES {
            if let Some(value) = sample.value(form)
                && !values.contains(&value)
            {
                values.push(value);
                samples.push(sample);
            }
        }
        samples
    }

    /// The value here of what `form` takes; none where it takes nothing of the kind.
    pub(super) fn value(self, form: &ArgumentForm) -> Option<ArgumentValue> {
        if self == Self::Null {
            return form.nullable.then_some(ArgumentValue::Null);
        }
        match &form.kind {
            ArgumentKind::Flag => match self {
                Self::Least => Some(false.into()),
                Self::Most => Some(true.into()),
                _ => None,
            },
            ArgumentKind::Integer { least, most } => self.whole(*least, *most),
            ArgumentKind::Number { least, most } => self.number(*least, *most),
            ArgumentKind::Text {
                least_chars,
                most_chars,
            } => (least_chars <= most_chars).then(|| self.text(*least_chars, *most_chars).into()),
            ArgumentKind::Parsed { like, least, most } => match self {
                Self::Least => least.as_deref(),
                Self::Most => most.as_deref(),
                Self::Between(_) => Some(&**like),
                _ => None,
            }
            .map(ArgumentValue::from),
            ArgumentKind::Variant { names } => {
                self.choice(names).map(|name| ArgumentValue::from(&**name))
            }
            ArgumentKind::Choice { values, .. } => self.choice(values).cloned(),
            // A kind this driver does not know: how it is filled is all that is known to be taken.
            _ => None,
        }
    }

    fn whole(self, least: Whole, most: Whole) -> Option<ArgumentValue> {
        let (from, to) = (least.get(), most.get());
        if from > to {
            // It takes nothing: an `Option` that is `None` is not held to its bounds.
            return None;
        }
        let at = match self {
            Self::Least => from,
            Self::Most => to,
            Self::Between(share) => from + (to - from) * i128::from(share) / 256,
            _ => return None,
        };
        Whole::new(at).map(ArgumentValue::Integer)
    }

    fn number(self, least: Option<Finite>, most: Option<Finite>) -> Option<ArgumentValue> {
        let ends = (least.map(Finite::get), most.map(Finite::get));
        if let (Some(from), Some(to)) = ends
            && from > to
        {
            return None;
        }
        let at = match self {
            Self::Least => ends
                .0
                .unwrap_or_else(|| ends.1.map_or(-VAST, |to| to.min(-VAST))),
            Self::Most => ends
                .1
                .unwrap_or_else(|| ends.0.map_or(VAST, |from| from.max(VAST))),
            Self::Between(share) => {
                let (from, to) = match ends {
                    (Some(from), Some(to)) => (from, to),
                    (Some(from), None) => (from, from + NEAR),
                    (None, Some(to)) => (to - NEAR, to),
                    (None, None) => (-NEAR, NEAR),
                };
                let share = f64::from(share) / 256.0;
                // Each end by itself, for what lies between two of them may be more than a number holds.
                from * (1.0 - share) + to * share
            }
            _ => return None,
        };
        Finite::new(at).map(ArgumentValue::Number)
    }

    /// A text of as many characters as fit, of those that are of this kind.
    fn text(self, least: u32, most: u32) -> String {
        // An application that bounds a text by a book is not sent one.
        let most = most.min(ArgumentKind::MAX_CHARS).max(least);
        let (of, chars) = match self {
            Self::Null | Self::Least => (PLAIN, least),
            Self::Most => (LONG, most),
            Self::Between(_) => (PLAIN, count(PLAIN).clamp(least, most)),
            Self::NotAscii => (NOT_ASCII, count(NOT_ASCII).clamp(least, most)),
        };
        let chars = usize::try_from(chars).unwrap_or(usize::MAX);
        of.chars().cycle().take(chars).collect()
    }

    fn choice<T>(self, of: &[T]) -> Option<&T> {
        match self {
            Self::Least => of.first(),
            Self::Most => of.last(),
            Self::Between(share) => of.get(of.len() * usize::from(share) / 256),
            _ => None,
        }
    }

    /// Where it lies, in words: `at its most`.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Null => "as null",
            Self::Least => "at its least",
            Self::Most => "at its most",
            Self::Between(_) => "between its ends",
            Self::NotAscii => "not in ASCII",
        }
    }
}

fn count(text: &str) -> u32 {
    u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use flui_protocol::arguments::{ArgumentForm, ArgumentKind, ArgumentValue, Finite, Whole};

    use super::Sample;

    /// Each kind of argument, what it is filled with and what is tried of it: every value one the form takes, none
    /// twice and none the one it is filled with.
    #[test]
    fn what_is_tried_of_each_kind_of_argument() {
        let whole = |least: i64, most: i64| ArgumentKind::Integer {
            least: least.into(),
            most: most.into(),
        };
        let number = |least, most| {
            let end = |number: Option<f64>| number.and_then(Finite::new);
            let (least, most) = (end(least), end(most));
            ArgumentKind::Number { least, most }
        };
        let text = |least_chars, most_chars| ArgumentKind::Text {
            least_chars,
            most_chars,
        };
        let names = |names: &[&'static str]| ArgumentKind::Variant {
            names: names.iter().map(|&name| name.into()).collect(),
        };
        let rows: [(ArgumentKind, ArgumentValue, &[ArgumentValue]); 18] = [
            (ArgumentKind::Flag, true.into(), &[false.into()]),
            (whole(1, 9), 1.into(), &[9.into(), 5.into()]),
            (whole(1, 1), 1.into(), &[]),
            // The widest there is does not overflow.
            (
                ArgumentKind::Integer {
                    least: Whole::MIN,
                    most: Whole::MAX,
                },
                0.into(),
                &[i64::MIN.into(), u64::MAX.into(), (i64::MAX / 2).into()],
            ),
            (
                number(Some(0.0), Some(1.0)),
                1.0.into(),
                &[0.0.into(), 0.5.into()],
            ),
            (
                number(Some(f64::MIN), Some(f64::MAX)),
                1.0.into(),
                &[f64::MIN.into(), f64::MAX.into(), 0.0.into()],
            ),
            (
                number(None, None),
                1.0.into(),
                &[
                    f64::from(f32::MIN).into(),
                    f64::from(f32::MAX).into(),
                    0.0.into(),
                ],
            ),
            (
                number(Some(5.0), None),
                5.0.into(),
                &[f64::from(f32::MAX).into(), 505.0.into()],
            ),
            (
                text(0, 4),
                "".into(),
                &[
                    "a lo".into(),
                    "hell".into(),
                    "\u{5E9}\u{5DC}\u{5D5}\u{5DD}".into(),
                ],
            ),
            // It takes nothing, which a field that holds nothing is not refused for.
            (whole(1, 0), 1.into(), &[]),
            (number(Some(1.0), Some(0.0)), 1.0.into(), &[]),
            (text(1, 0), "".into(), &[]),
            // Past what an `f32` holds, the one bound is the end.
            (number(Some(1e300), None), 1e300.into(), &[]),
            (
                ArgumentKind::Choice {
                    values: vec![5.into(), 10.into(), 20.into()],
                    more: 0,
                },
                10.into(),
                &[5.into(), 20.into()],
            ),
            (names(&["Small"]), "Small".into(), &[]),
            (
                names(&["Small", "Medium", "Large"]),
                "Small".into(),
                &["Large".into(), "Medium".into()],
            ),
            (
                ArgumentKind::Parsed {
                    like: "2026-12-24".into(),
                    least: Some("2026-01-01".into()),
                    most: None,
                },
                "2026-12-24".into(),
                &["2026-01-01".into()],
            ),
            (ArgumentKind::Unknown, "as it is".into(), &[]),
        ];
        for (kind, filled, tried) in rows {
            let form = ArgumentForm::new("argument", kind, filled);
            let values = |form: &ArgumentForm| -> Vec<ArgumentValue> {
                let samples = Sample::all_of(form);
                let values = samples.iter().filter_map(|sample| sample.value(form));
                values.collect()
            };
            assert_eq!(values(&form), tried, "{form:?}");
            let or_none = form.nullable(true);
            assert_eq!(values(&or_none)[0], ArgumentValue::Null);
            assert_eq!(values(&or_none)[1..], *tried);
        }
    }

    /// A text is never longer than the field takes, nor sent as long as a book.
    #[test]
    fn a_text_keeps_within_its_length() {
        for (least, most) in [(0, 0), (3, 3), (0, 200), (7, u32::MAX), (5000, 5000)] {
            let kind = ArgumentKind::Text {
                least_chars: least,
                most_chars: most,
            };
            let form = ArgumentForm::new("note", kind, ArgumentValue::Null);
            for sample in Sample::all_of(&form) {
                let Some(ArgumentValue::Text(text)) = sample.value(&form) else {
                    panic!("{sample:?} of a text is a text");
                };
                let chars = u32::try_from(text.chars().count()).expect("it is short");
                assert!((least..=most).contains(&chars), "{sample:?}: {chars}");
                assert!(chars <= ArgumentKind::MAX_CHARS.max(least), "{chars}");
            }
        }
    }
}

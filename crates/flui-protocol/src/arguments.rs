//! The arguments of an operation an element offers: a command or a click whose intent lets some of its
//! fields be set (ADR-0526).
//!
//! A node carries an [`ActionForm`] for each such operation, with an [`ArgumentForm`] for each open field:
//! its [`ArgumentKind`] with the bounds it has now, and the value the application filled it with. A call
//! gives [`ArgumentValues`] by those names and keeps the filled value of each name it leaves out. What a
//! field does not take is told by [`WrongArguments`], all wrong ones at once.
//!
//! The types are plain: a form is described and a value is read into its field without the `serde` feature,
//! which only what speaks to an agent turns on (ADR-0402).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use crate::tree::TextLimit;
use crate::tree::element_line::Quoted;
use crate::wire::ActionName;

#[cfg(feature = "serde")]
mod wire;

/// A whole number of an application's integers: `i64::MIN..=u64::MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Whole(i128);

impl Whole {
    /// The least one, `i64::MIN`.
    pub const MIN: Self = Self(i64::MIN as i128);
    /// The greatest one, `u64::MAX`.
    pub const MAX: Self = Self(u64::MAX as i128);

    /// `number`, where an integer of 64 bits holds it.
    #[must_use]
    pub const fn new(number: i128) -> Option<Self> {
        if number >= Self::MIN.0 && number <= Self::MAX.0 {
            Some(Self(number))
        } else {
            None
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> i128 {
        self.0
    }
}

impl From<i64> for Whole {
    fn from(number: i64) -> Self {
        Self(number.into())
    }
}

impl From<u64> for Whole {
    fn from(number: u64) -> Self {
        Self(number.into())
    }
}

impl fmt::Display for Whole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A number that is neither infinite nor `NaN`, so that JSON writes it and it equals itself.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Finite(f64);

impl Eq for Finite {}

impl Finite {
    /// `number`, where it is finite.
    #[must_use]
    pub const fn new(number: f64) -> Option<Self> {
        if number.is_finite() {
            Some(Self(number))
        } else {
            None
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl fmt::Display for Finite {
    /// With its point, `1.0`, by which a reader tells it from a whole number.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

/// A value of an argument: a scalar of JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "JSON has these scalars")]
pub enum ArgumentValue {
    /// No value, which only a [`nullable`](ArgumentForm::nullable) argument takes.
    Null,
    /// `true` or `false`.
    Flag(bool),
    /// A whole number.
    Integer(Whole),
    /// A number with a point.
    Number(Finite),
    /// A text, or the name of a variant.
    Text(String),
}

impl ArgumentValue {
    /// The value as the program's source writes it: a name bare, any other text quoted and cut to `limit`.
    fn written(&self, limit: TextLimit) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Flag(flag) => flag.to_string(),
            Self::Integer(whole) => whole.to_string(),
            Self::Number(number) => number.to_string(),
            Self::Text(text) => Quoted::new(text, limit).to_string(),
        }
    }
}

impl fmt::Display for ArgumentValue {
    /// As a message names it: a long text is cut.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.written(TextLimit::LEAST))
    }
}

impl From<bool> for ArgumentValue {
    fn from(flag: bool) -> Self {
        Self::Flag(flag)
    }
}

macro_rules! whole_numbers {
    ($($number:ty as $wide:ty),+) => {$(
        impl From<$number> for ArgumentValue {
            fn from(number: $number) -> Self {
                Self::Integer(<$wide>::from(number).into())
            }
        }
    )+};
}

whole_numbers!(
    i8 as i64, i16 as i64, i32 as i64, i64 as i64, u8 as u64, u16 as u64, u32 as u64, u64 as u64
);

impl From<usize> for ArgumentValue {
    fn from(number: usize) -> Self {
        // No target has a pointer wider than 64 bits.
        u64::try_from(number).unwrap_or(u64::MAX).into()
    }
}

impl From<isize> for ArgumentValue {
    fn from(number: isize) -> Self {
        // No target has a pointer wider than 64 bits.
        i64::try_from(number).unwrap_or(i64::MAX).into()
    }
}

impl From<f64> for ArgumentValue {
    /// A number that is not finite has no JSON: it is given as its name, `"NaN"` or `"inf"`, which no
    /// argument that is a number takes.
    fn from(number: f64) -> Self {
        Finite::new(number).map_or_else(|| Self::Text(number.to_string()), Self::Number)
    }
}

impl From<f32> for ArgumentValue {
    fn from(number: f32) -> Self {
        f64::from(number).into()
    }
}

impl From<&str> for ArgumentValue {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for ArgumentValue {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl<T: Into<Self>> From<Option<T>> for ArgumentValue {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

/// The values a call gives, each under the name of its argument and each name once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArgumentValues(BTreeMap<String, ArgumentValue>);

impl ArgumentValues {
    /// The most bytes the names and the texts of one call take together.
    pub const MAX_BYTES: usize = 64 * 1024;

    /// No value: the operation as it is filled.
    #[must_use]
    pub const fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// These, with `name` as `value`, in place of what it was given before.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, value: impl Into<ArgumentValue>) -> Self {
        self.0.insert(name.into(), value.into());
        self
    }

    /// The value given for `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ArgumentValue> {
        self.0.get(name)
    }

    /// The values with their names, in the order of the names.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &ArgumentValue)> {
        self.0.iter().map(|(name, value)| (name.as_str(), value))
    }

    /// Whether none is given.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The bytes the names and the texts take together, at most [`MAX_BYTES`](Self::MAX_BYTES) of which an
    /// operation reads.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.iter()
            .map(|(name, value)| Self::bytes_of(name, value))
            .sum()
    }

    /// The bytes `value` for `name` takes.
    fn bytes_of(name: &str, value: &ArgumentValue) -> usize {
        name.len()
            + match value {
                ArgumentValue::Text(text) => text.len(),
                _ => 0,
            }
    }

    /// What an operation with no open field answers: `None` where nothing is given, and otherwise that it
    /// knows no such name.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] naming each value given.
    pub fn none_is_known<T>(&self) -> Result<Option<T>, WrongArguments> {
        if self.is_empty() {
            return Ok(None);
        }
        let wrong = self
            .iter()
            .map(|(name, value)| WrongArgument::unknown(name, value.clone()));
        Err(WrongArguments::new(wrong.collect(), Vec::new()))
    }
}

/// A command by its label, with arguments where it takes some: `"Archive Alice"`, or
/// `CommandCall::new("Add Apples").with("count", 12)`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a command is its label and its arguments"
)]
pub struct CommandCall {
    /// The label it is offered under.
    pub label: String,
    /// The values it is given.
    pub arguments: ArgumentValues,
}

impl CommandCall {
    /// The command labelled `label`, as the application filled it.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            arguments: ArgumentValues::new(),
        }
    }

    /// The command, with its argument `name` as `value`.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, value: impl Into<ArgumentValue>) -> Self {
        self.arguments = self.arguments.with(name, value);
        self
    }
}

impl From<&str> for CommandCall {
    fn from(label: &str) -> Self {
        Self::new(label)
    }
}

impl From<String> for CommandCall {
    fn from(label: String) -> Self {
        Self::new(label)
    }
}

impl From<&String> for CommandCall {
    fn from(label: &String) -> Self {
        Self::new(label)
    }
}

/// What an argument takes, with the bounds it has now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ArgumentKind {
    /// `true` or `false`.
    Flag,
    /// A whole number, both ends included.
    Integer {
        /// The least it may be.
        least: Whole,
        /// The most it may be.
        most: Whole,
    },
    /// A number, both ends included.
    Number {
        /// The least it may be, where it has a least.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        least: Option<Finite>,
        /// The most it may be, where it has a most.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        most: Option<Finite>,
    },
    /// Any text of a length within these.
    Text {
        /// The fewest characters it has.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        least_chars: u32,
        /// The most characters it has.
        most_chars: u32,
    },
    /// A text that the application reads as a value of a type of its own, such as a date.
    Parsed {
        /// One text it reads, which shows how the others are written.
        like: Cow<'static, str>,
        /// The least value, written so, where it has a least.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        least: Option<String>,
        /// The greatest value, written so, where it has a greatest.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        most: Option<String>,
    },
    /// One of the names the program has for it.
    Variant {
        /// The names.
        names: Vec<Cow<'static, str>>,
    },
    /// One of the values the application has now.
    Choice {
        /// The values, the first [`MAX_LISTED`](Self::MAX_LISTED) of them.
        values: Vec<ArgumentValue>,
        /// How many more there are.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        more: usize,
    },
    /// A kind a newer schema added: its default is what is known to be taken.
    #[cfg_attr(feature = "serde", serde(other))]
    Unknown,
}

impl ArgumentKind {
    /// The most characters a text has where the application gives no bound.
    pub const MAX_CHARS: u32 = 4096;

    /// The most values of a [`Choice`](Self::Choice) that are listed.
    pub const MAX_LISTED: usize = 64;

    /// The kind as an outline writes it: `1..=12`, `true|false`, `Small|Large`, `text(..=200)`.
    fn written(&self, limit: TextLimit) -> String {
        let quoted = |text| Quoted::new(text, limit).to_string();
        match self {
            Self::Flag => "true|false".to_owned(),
            Self::Integer { least, most } => format!("{least}..={most}"),
            Self::Number {
                least: None,
                most: None,
            } => "number".to_owned(),
            Self::Number { least, most } => range(
                least.map(|it| it.to_string()),
                most.map(|it| it.to_string()),
            ),
            Self::Text {
                least_chars: 0,
                most_chars: Self::MAX_CHARS,
            } => "text".to_owned(),
            Self::Text {
                least_chars,
                most_chars,
            } => {
                let least = (*least_chars > 0).then(|| least_chars.to_string());
                format!("text({})", range(least, Some(most_chars.to_string())))
            }
            Self::Parsed { like, least, most } => {
                let mut written = format!("text like {}", quoted(like));
                if least.is_some() || most.is_some() {
                    let bounds = range(least.as_deref().map(quoted), most.as_deref().map(quoted));
                    let _ = write!(written, " in {bounds}");
                }
                written
            }
            Self::Variant { names } => {
                let names: Vec<String> = names.iter().map(|name| bare(name, limit)).collect();
                names.join("|")
            }
            Self::Choice { values, more } => {
                let mut written: Vec<String> =
                    values.iter().map(|value| value.written(limit)).collect();
                if *more > 0 {
                    written.push(format!("… {more} more"));
                }
                written.join("|")
            }
            Self::Unknown => "unknown".to_owned(),
        }
    }

    /// The texts that came from the application's data, which [`written`](Self::written) quotes.
    fn texts(&self) -> impl Iterator<Item = &str> {
        let (like, least, most) = match self {
            Self::Parsed { like, least, most } => {
                (Some(&**like), least.as_deref(), most.as_deref())
            }
            _ => (None, None, None),
        };
        let values = match self {
            Self::Choice { values, .. } => values.as_slice(),
            _ => &[],
        };
        let values = values.iter().filter_map(|value| match value {
            ArgumentValue::Text(text) => Some(text.as_str()),
            _ => None,
        });
        [like, least, most].into_iter().flatten().chain(values)
    }
}

impl fmt::Display for ArgumentKind {
    /// As a message names it: a long text is cut.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.written(TextLimit::LEAST))
    }
}

/// `least..=most`, an end left out where there is none.
fn range(least: Option<String>, most: Option<String>) -> String {
    let least = least.unwrap_or_default();
    match most {
        Some(most) => format!("{least}..={most}"),
        None => format!("{least}.."),
    }
}

/// `name` as the program's source writes it, and quoted where it is no name of a program or too long for one,
/// so that no name ends the line it is in or takes it over.
fn bare(name: &str, limit: TextLimit) -> String {
    /// The longest name written bare whatever the limit.
    const LONGEST: usize = 100;
    let is_name = !name.is_empty()
        && name.len() <= LONGEST
        && name
            .chars()
            .all(|char| char == '_' || char.is_alphanumeric());
    if is_name {
        name.to_owned()
    } else {
        Quoted::new(name, limit).to_string()
    }
}

/// One argument of an operation: a field of its intent that a call may set.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ArgumentForm {
    /// The name a call gives it by.
    pub name: Cow<'static, str>,
    /// What it means, as the program documents it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "str::is_empty")
    )]
    pub description: Cow<'static, str>,
    /// What it takes.
    pub kind: ArgumentKind,
    /// Whether it takes `null` too: the application then asks for it, or goes without.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub nullable: bool,
    /// The value the application filled in, which it keeps in a call that leaves its name out.
    pub default: ArgumentValue,
}

impl ArgumentForm {
    /// The argument `name`, which takes `kind` and holds `default`.
    #[must_use]
    pub fn new(
        name: impl Into<Cow<'static, str>>,
        kind: ArgumentKind,
        default: ArgumentValue,
    ) -> Self {
        Self {
            name: name.into(),
            description: Cow::Borrowed(""),
            kind,
            nullable: false,
            default,
        }
    }

    /// The argument, meaning `description`.
    #[must_use]
    pub fn description(mut self, description: impl Into<Cow<'static, str>>) -> Self {
        self.description = description.into();
        self
    }

    /// The argument, taking `null` where `nullable` holds.
    #[must_use]
    pub const fn nullable(mut self, nullable: bool) -> Self {
        self.nullable = nullable;
        self
    }

    /// The argument as an outline writes it: `count: 1..=12 = 1`, `day?: text like "2027-01-31"`.
    fn written(&self, limit: TextLimit) -> String {
        let name = bare(&self.name, limit);
        let nullable = if self.nullable { "?" } else { "" };
        let mut written = format!("{name}{nullable}: {}", self.kind.written(limit));
        let default = match (&self.kind, &self.default) {
            (_, ArgumentValue::Null) => return written,
            (ArgumentKind::Variant { .. }, ArgumentValue::Text(name)) => bare(name, limit),
            (_, default) => default.written(limit),
        };
        let _ = write!(written, " = {default}");
        written
    }

    /// The texts that came from the application's data.
    fn texts(&self) -> impl Iterator<Item = &str> {
        let default = match (&self.kind, &self.default) {
            (ArgumentKind::Variant { .. }, _) => None,
            (_, ArgumentValue::Text(text)) => Some(text.as_str()),
            _ => None,
        };
        self.kind.texts().chain(default)
    }
}

/// An operation of an element that takes arguments: the call that does it, and what the call may give.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActionForm {
    /// The action a call names.
    pub action: ActionName,
    /// The label it names beside it, for `command`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub command: Option<String>,
    /// What it takes.
    pub arguments: Vec<ArgumentForm>,
}

impl ActionForm {
    /// `action`, taking `arguments`.
    #[must_use]
    pub const fn new(action: ActionName, arguments: Vec<ArgumentForm>) -> Self {
        Self {
            action,
            command: None,
            arguments,
        }
    }

    /// The command labelled `command`, taking `arguments`.
    #[must_use]
    pub fn command(command: impl Into<String>, arguments: Vec<ArgumentForm>) -> Self {
        Self {
            command: Some(command.into()),
            ..Self::new(ActionName::Command, arguments)
        }
    }

    /// Its arguments as an outline writes them behind the operation: `(count: 1..=12 = 1)`.
    pub(crate) fn signature(&self, limit: TextLimit) -> String {
        let arguments: Vec<String> = self
            .arguments
            .iter()
            .map(|form| form.written(limit))
            .collect();
        format!("({})", arguments.join(", "))
    }

    /// The texts of its signature that came from the application's data.
    pub(crate) fn texts(&self) -> impl Iterator<Item = &str> {
        self.arguments.iter().flat_map(ArgumentForm::texts)
    }
}

/// A value an operation does not take.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WrongArgument {
    /// The name it was given by, or that of an argument another one leaves out of its bounds.
    pub name: String,
    /// The value.
    pub value: ArgumentValue,
    /// What the argument takes beside the other values of the call; absent where the operation has no
    /// argument of this name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub expected: Option<ArgumentKind>,
    /// What the application said of a text it could not read.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub detail: Option<String>,
}

impl WrongArgument {
    /// `value` for `name`, which the operation does not have.
    #[must_use]
    pub fn unknown(name: impl Into<String>, value: ArgumentValue) -> Self {
        Self {
            name: name.into(),
            value,
            expected: None,
            detail: None,
        }
    }

    /// `value` for `name`, which takes `expected`.
    #[must_use]
    pub fn unfit(name: impl Into<String>, value: ArgumentValue, expected: ArgumentKind) -> Self {
        Self {
            expected: Some(expected),
            ..Self::unknown(name, value)
        }
    }

    /// The value, of which the application says `detail`.
    #[must_use]
    pub fn detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail;
        self
    }
}

impl fmt::Display for WrongArgument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = bare(&self.name, TextLimit::LEAST);
        let Self {
            value,
            expected,
            detail,
            ..
        } = self;
        match expected {
            Some(expected) => write!(f, "{name} takes {expected}, not {value}")?,
            None => write!(f, "there is no argument {name}")?,
        }
        match detail {
            Some(detail) => write!(f, " ({})", Quoted::new(detail, TextLimit::LEAST)),
            None => Ok(()),
        }
    }
}

/// Every value of a call the operation does not take, and what it takes now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WrongArguments {
    /// The values, one for each wrong argument.
    pub wrong: Vec<WrongArgument>,
    /// The arguments the operation has, as they are now.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub forms: Vec<ArgumentForm>,
}

impl WrongArguments {
    /// The values `wrong` of an operation that takes `forms`.
    #[must_use]
    pub const fn new(wrong: Vec<WrongArgument>, forms: Vec<ArgumentForm>) -> Self {
        Self { wrong, forms }
    }
}

impl fmt::Display for WrongArguments {
    /// The first of them, and how many more there are: a call may give thousands of names.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const TOLD: usize = 16;
        for (at, wrong) in self.wrong.iter().take(TOLD).enumerate() {
            if at > 0 {
                f.write_str("; ")?;
            }
            wrong.fmt(f)?;
        }
        match self.wrong.len().saturating_sub(TOLD) {
            0 => Ok(()),
            more => write!(f, "; {more} more are wrong"),
        }
    }
}

impl std::error::Error for WrongArguments {}

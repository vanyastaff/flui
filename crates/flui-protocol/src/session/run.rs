//! Which run of an app a conversation is with (ADR-0421 §5): the [`Epoch`] an app's agent draws
//! as it starts, which the app checks, and the [`RunTag`] its supervisor counts, which a person or
//! a model reads.
//!
//! A handle (`w1`, `e12`, a recording's number) is minted by one process and starts over in the
//! next, so a handle kept across a restart names whatever the new process numbered so. A request
//! that carries the epoch of the hello its handles came with is refused `stale` by any other run.

use std::fmt;
use std::num::{NonZeroU16, NonZeroU32};
use std::str::FromStr;

/// Crockford's base 32 in lower case: the digits and the letters but `i`, `l`, `o` and `u`.
const CROCKFORD: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// How many characters an [`Epoch`] prints as: 32 bits in fives.
const EPOCH_LEN: usize = 7;

/// One run of an app's agent service, drawn at random as the service starts and compared for
/// equality only. Printed as seven characters of lower-case Crockford base 32 (`3k7f2m9`), so no
/// two values print alike and none reads as a handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Epoch(NonZeroU32);

/// How many zeros in a row a source of random numbers may give: it gives four once in 2^128
/// services, so one that does is not random.
const DRAWS: usize = 4;

impl Epoch {
    /// The epoch `draw` gives: the operating system's random source on a native host, the page's
    /// in a browser, the count of a headless host's services, whose runs repeat. A zero is drawn
    /// again. A host makes its epochs here and nowhere else: a constant, or one read from a text,
    /// would tell no run from another.
    ///
    /// # Errors
    ///
    /// [`EpochUnavailable`] when the source fails or gives nothing but zeros. The host then
    /// serves no agent: a handle of a run that cannot be told from another could name the wrong
    /// element.
    pub fn try_new<E>(
        mut draw: impl FnMut() -> Result<u32, E>,
    ) -> Result<Self, EpochUnavailable<E>> {
        for _ in 0..DRAWS {
            let drawn = draw().map_err(EpochUnavailable::Source)?;
            if let Some(drawn) = NonZeroU32::new(drawn) {
                return Ok(Self(drawn));
            }
        }
        Err(EpochUnavailable::OnlyZeros)
    }
}

/// Why a host has no [`Epoch`] to serve under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EpochUnavailable<E> {
    /// The source failed.
    Source(E),
    /// The source gave zero each time.
    OnlyZeros,
}

impl<E: fmt::Display> fmt::Display for EpochUnavailable<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => write!(f, "the source of random numbers failed: {error}"),
            Self::OnlyZeros => f.write_str("the source of random numbers gave only zeros"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for EpochUnavailable<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Source(error) => Some(error),
            Self::OnlyZeros => None,
        }
    }
}

impl fmt::Display for Epoch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut left = self.0.get();
        let mut text = [0_u8; EPOCH_LEN];
        for character in text.iter_mut().rev() {
            *character = CROCKFORD[(left % 32) as usize];
            left /= 32;
        }
        f.pad(std::str::from_utf8(&text).map_err(|_| fmt::Error)?)
    }
}

/// Why a string is not an [`Epoch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseEpochError(());

impl fmt::Display for ParseEpochError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "not an epoch: expected the seven characters an app's hello names, such as `3k7f2m9`",
        )
    }
}

impl std::error::Error for ParseEpochError {}

impl FromStr for Epoch {
    type Err = ParseEpochError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let refuse = ParseEpochError(());
        if text.len() != EPOCH_LEN {
            return Err(refuse);
        }
        let mut value = 0_u64;
        for character in text.bytes() {
            let Some(digit) = CROCKFORD.iter().position(|known| *known == character) else {
                return Err(refuse);
            };
            value = value * 32 + digit as u64;
        }
        u32::try_from(value)
            .ok()
            .and_then(NonZeroU32::new)
            .map(Self)
            .ok_or(refuse)
    }
}

/// The count of an app's runs under the supervisor that started it, `1` to `zzz` (46 655), in
/// lower-case base 36: what a front end puts before the handles of a run (`2/w1/e12`), so a
/// person or a model sees which run a handle is of.
///
/// An app that nothing counts, started by a person or a test, is run `1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunTag(NonZeroU16);

impl RunTag {
    /// The tag of a session's first run, and of an app nothing counts.
    pub const FIRST: Self = Self(NonZeroU16::MIN);

    /// The last tag, `zzz`.
    const LAST: u16 = 36 * 36 * 36 - 1;

    /// The tag of the run after this one.
    ///
    /// # Errors
    ///
    /// [`RunTagExhausted`] after `zzz`: a tag used again would name two runs, so the count never
    /// wraps.
    pub const fn next(self) -> Result<Self, RunTagExhausted> {
        if self.0.get() >= Self::LAST {
            return Err(RunTagExhausted);
        }
        match self.0.checked_add(1) {
            Some(next) => Ok(Self(next)),
            None => Err(RunTagExhausted),
        }
    }
}

impl fmt::Display for RunTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut left = self.0.get();
        let mut text = [0_u8; 3];
        let mut start = text.len();
        while left > 0 {
            start -= 1;
            text[start] = b"0123456789abcdefghijklmnopqrstuvwxyz"[usize::from(left % 36)];
            left /= 36;
        }
        f.pad(std::str::from_utf8(&text[start..]).map_err(|_| fmt::Error)?)
    }
}

/// Every tag a supervisor can count was used: a new session counts from `1` again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunTagExhausted;

impl fmt::Display for RunTagExhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the app was started 46655 times, the most one session counts")
    }
}

impl std::error::Error for RunTagExhausted {}

/// Why a string is not a [`RunTag`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseRunTagError(());

impl fmt::Display for ParseRunTagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "not a run's tag: expected one to three digits and lower-case letters, the first not \
             `0`",
        )
    }
}

impl std::error::Error for ParseRunTagError {}

impl FromStr for RunTag {
    type Err = ParseRunTagError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let refuse = ParseRunTagError(());
        if text.len() > 3 || text.starts_with('0') {
            return Err(refuse);
        }
        let mut value = 0_u16;
        for character in text.bytes() {
            let digit = match character {
                b'0'..=b'9' => character - b'0',
                b'a'..=b'z' => character - b'a' + 10,
                _ => return Err(refuse),
            };
            value = value * 36 + u16::from(digit);
        }
        NonZeroU16::new(value).map(Self).ok_or(refuse)
    }
}

#[cfg(feature = "serde")]
mod wire {
    use std::borrow::Cow;

    use super::{Epoch, RunTag};

    impl serde::Serialize for Epoch {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(self)
        }
    }

    impl<'de> serde::Deserialize<'de> for Epoch {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            <Cow<'de, str>>::deserialize(d)?
                .parse()
                .map_err(serde::de::Error::custom)
        }
    }

    impl serde::Serialize for RunTag {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(self)
        }
    }

    impl<'de> serde::Deserialize<'de> for RunTag {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            <Cow<'de, str>>::deserialize(d)?
                .parse()
                .map_err(serde::de::Error::custom)
        }
    }
}

#[cfg(feature = "schemars")]
impl schemars::JsonSchema for Epoch {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Epoch".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "One run of the app, as its hello names it",
            "type": "string",
            "pattern": "^[0-3][0-9a-hjkmnp-tv-z]{6}$"
        })
    }
}

#[cfg(feature = "schemars")]
impl schemars::JsonSchema for RunTag {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RunTag".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "The count of the app's runs in one session, in base 36",
            "type": "string",
            "pattern": "^[1-9a-z][0-9a-z]{0,2}$"
        })
    }
}

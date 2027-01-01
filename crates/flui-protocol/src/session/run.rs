//! Which run of an app a conversation is with (ADR-0421 §5): the [`Epoch`] an app's agent draws
//! as it starts, which the app checks, and the [`RunMark`] a front end shows of it, which a person
//! or a model reads (ADR-0502).
//!
//! A handle (`w1`, `e12`, a recording's number) is minted by one process and starts over in the
//! next, so a handle kept across a restart names whatever the new process numbered so. A request
//! that carries the epoch of the hello its handles came with is refused `stale` by any other run.

use std::fmt;
use std::num::NonZeroU32;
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
        write_base_32::<EPOCH_LEN>(self.0.get(), f)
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
        read_base_32::<EPOCH_LEN>(text)
            .and_then(|value| u32::try_from(value).ok())
            .and_then(NonZeroU32::new)
            .map(Self)
            .ok_or(ParseEpochError(()))
    }
}

/// What a front end writes of a run behind each handle it shows (`w1/e12@7f2m`): the last four
/// characters of the run's [`Epoch`].
///
/// It comes from the run itself, so whoever connects to one run writes one mark, and nobody has to
/// count runs or remember them. Two runs share a mark once in 2^20: a handle kept across a restart
/// is refused in every other case. The app compares the whole epoch, so what the mark lets through
/// is a caller's old handle alone, never a request made to the run before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunMark(u32);

/// How many characters a [`RunMark`] prints as.
const MARK_LEN: usize = 4;

impl Epoch {
    /// What stands for this run behind its handles.
    #[must_use]
    pub const fn mark(self) -> RunMark {
        RunMark(self.0.get() % (1 << (5 * MARK_LEN)))
    }
}

impl fmt::Display for RunMark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_base_32::<MARK_LEN>(self.0, f)
    }
}

/// Why a text is not a handle with the run it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadQualifiedError {
    /// It names no run.
    Unmarked,
    /// What it names is no run's mark.
    NoMark,
    /// It names a run more than once.
    MarkedTwice,
}

impl fmt::Display for ReadQualifiedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unmarked => {
                "it does not say which run of the app it is of: write it as an answer does, with \
                 what follows the `@` (`e12@7f2m`)"
            }
            Self::NoMark => {
                "what follows the `@` names no run of an app: write it as an answer does \
                 (`e12@7f2m`)"
            }
            Self::MarkedTwice => {
                "it names its run more than once: write that at the end alone (`w1/e12@7f2m`)"
            }
        })
    }
}

impl std::error::Error for ReadQualifiedError {}

/// A handle as a front end writes it for a caller that outlives its connection, a model or a
/// shell: the handle, and the mark of the run that minted it. One that lost its mark on the way is
/// of no run, so it is refused and never taken for the present one's.
///
/// The wire never carries it: a front end writes it over an answer and takes it off a call, and the
/// app is told the run by its [`Epoch`].
///
/// ```
/// use flui_protocol::session::{Epoch, QualifiedHandle, ReadQualifiedError};
///
/// let run = "3k77f2m".parse::<Epoch>().expect("an epoch").mark();
/// let shown = QualifiedHandle::new("w1/e12", run).to_string();
/// assert_eq!(shown, "w1/e12@7f2m");
/// assert_eq!(QualifiedHandle::read(&shown), Ok(QualifiedHandle::new("w1/e12", run)));
/// assert_eq!(QualifiedHandle::read("w1/e12"), Err(ReadQualifiedError::Unmarked));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct QualifiedHandle<H> {
    /// The handle, as the app names it.
    pub handle: H,
    /// The run it is of.
    pub run: RunMark,
}

/// What stands between a handle and its run's mark. No handle and no mark holds one.
const OF_RUN: char = '@';

impl<H> QualifiedHandle<H> {
    /// `handle` of run `run`.
    #[must_use]
    pub const fn new(handle: H, run: RunMark) -> Self {
        Self { handle, run }
    }
}

impl<'a> QualifiedHandle<&'a str> {
    /// What of `text` stands before the mark of a run, all of it where there is none: what a reader
    /// goes by to tell a handle from another text, whatever run it names.
    #[must_use]
    pub fn unmarked(text: &'a str) -> &'a str {
        text.split_once(OF_RUN).map_or(text, |(handle, _)| handle)
    }

    /// Reads `text` as [`Display`](fmt::Display) writes it. Whether what stands before the mark is
    /// a handle is for its type to say.
    ///
    /// # Errors
    ///
    /// Why `text` does not say, once, which run it is of.
    pub fn read(text: &'a str) -> Result<Self, ReadQualifiedError> {
        let (handle, mark) = text
            .rsplit_once(OF_RUN)
            .ok_or(ReadQualifiedError::Unmarked)?;
        if handle.contains(OF_RUN) {
            return Err(ReadQualifiedError::MarkedTwice);
        }
        let run = read_base_32::<MARK_LEN>(mark)
            .and_then(|mark| u32::try_from(mark).ok())
            .ok_or(ReadQualifiedError::NoMark)?;
        Ok(Self::new(handle, RunMark(run)))
    }
}

impl<H: fmt::Display> fmt::Display for QualifiedHandle<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{OF_RUN}{}", self.handle, self.run)
    }
}

/// Writes the last `LEN` fives of bits of `value`, a character each.
fn write_base_32<const LEN: usize>(value: u32, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut left = value;
    let mut text = [0_u8; LEN];
    for character in text.iter_mut().rev() {
        *character = CROCKFORD[(left % 32) as usize];
        left /= 32;
    }
    f.pad(std::str::from_utf8(&text).map_err(|_| fmt::Error)?)
}

/// What `text` writes when it is `LEN` characters of the alphabet, twelve at most.
fn read_base_32<const LEN: usize>(text: &str) -> Option<u64> {
    const { assert!(LEN <= 12, "a longer text does not fit") };
    if text.len() != LEN {
        return None;
    }
    let digit = |character| CROCKFORD.iter().position(|known| *known == character);
    text.bytes().try_fold(0, |value, character| {
        Some(value * 32 + digit(character)? as u64)
    })
}

#[cfg(feature = "serde")]
mod wire {
    use std::borrow::Cow;

    use super::Epoch;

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

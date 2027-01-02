//! [`EngineValue`]: a fact an engine of the system tells, or never does.

/// A fact an engine of the system tells of what it shows: of a web page, of a video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a fact is told, will be, or never is"
)]
pub enum EngineValue<T> {
    /// Not yet.
    #[default]
    NotYet,
    /// This engine never tells it, as a browser of a web page of another origin.
    Never,
    /// It is this.
    Is(T),
}

impl<T> EngineValue<T> {
    /// The fact, if it was told.
    pub fn ok(self) -> Option<T> {
        match self {
            Self::Is(fact) => Some(fact),
            Self::NotYet | Self::Never => None,
        }
    }

    /// The fact by reference.
    pub const fn as_ref(&self) -> EngineValue<&T> {
        match self {
            Self::NotYet => EngineValue::NotYet,
            Self::Never => EngineValue::Never,
            Self::Is(fact) => EngineValue::Is(fact),
        }
    }
}

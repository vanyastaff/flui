//! Text input: the input method capability a window offers
//! ([`PlatformTextInput`](crate::PlatformTextInput)), the composition events
//! a backend reports ([`ImeEvent`](crate::ImeEvent)), the text store an
//! input method pulls from ([`store`], ADR-0090), and the fields the system
//! fills from what it saved ([`autofill`], ADR-0647).

pub mod autofill;
pub(crate) mod ime;
pub(crate) mod input;
pub mod spelling;
pub mod store;

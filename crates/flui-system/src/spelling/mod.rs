//! The system's spell checker, as the providers of the contract crate's
//! [`SpellingCapability`](flui_platform::text::spelling::SpellingCapability) (ADR-0566 §6).

#[cfg(any(target_os = "linux", windows, test))]
mod checker_thread;
#[cfg(target_os = "linux")]
mod hunspell;
#[cfg(target_os = "ios")]
pub(crate) mod ios;
#[cfg(any(target_os = "linux", windows, target_os = "ios"))]
mod languages;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "the block AppKit answers through")]
pub(crate) mod macos;
#[cfg(windows)]
#[expect(unsafe_code, reason = "COM and the names of scripts")]
pub(crate) mod windows;

#[cfg(any(target_os = "linux", windows))]
pub(crate) use checker_thread::{CheckerThread, Dictionary, Words};

use std::cell::OnceCell;

use flui_platform::capability::ProviderContext;
use flui_platform::text::spelling::{SpellChecker, Spelling};

/// The one [`Spelling`] of a UI runtime: a word the user ignores in one field is right in all.
#[derive(Default)]
struct OfTheRuntime(OnceCell<Spelling>);

/// The handle of the runtime that acquires in `ctx`, over the checker `start` gives the first
/// time.
pub(crate) fn of_the_runtime<C: SpellChecker>(
    ctx: &ProviderContext<'_>,
    start: impl FnOnce() -> C,
) -> Spelling {
    ctx.runtime_local::<OfTheRuntime>()
        .0
        .get_or_init(|| Spelling::new(start(), ctx.completions().clone()))
        .clone()
}

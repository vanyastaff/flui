//! The app's font registration door, and the notice every UI runtime gets when
//! the app's fonts change (ADR-0416 §2, §7).
//!
//! A face registered here goes into the app's one `FontCollection`, which
//! every UI runtime measures, paints and places carets with. The host's faces
//! reach the same collection from the feed the runtime started off the owner
//! thread. Either change raises the collection's generation, and every UI runtime
//! the runtime hosts is told so on an owner turn ([`announce_font_change`]):
//! its next frame lays out again the text measured before the change.

use std::borrow::Cow;

use flui_painting::RegisterFontError;

use super::host::APP_RUNTIME;
use super::owner_dispatch::RuntimeDispatcher;

/// Why [`register_font`] refused a font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FontRegistrationError {
    /// The bytes hold no face.
    #[error(transparent)]
    Font(#[from] RegisterFontError),
    /// The same bytes were registered before. A face is never added twice,
    /// so a repeated call changes nothing and lays nothing out again.
    #[error("these font bytes are already registered")]
    AlreadyRegistered,
    /// Called while the app's runtime was borrowed on this thread, from code
    /// the runtime itself was running (a drop or callback inside one of its
    /// own operations). Nothing was registered; call again from app code.
    #[error("the app runtime is busy on this thread")]
    RuntimeBusy,
}

/// Registers every face in `font_bytes` with the app, for measurement, paint
/// and carets alike.
///
/// Call on the thread that runs the app, before it starts or while it runs
/// (from a widget callback, for example). The face is added to the app's
/// font collection, which measures, paints and places carets in text, and
/// every UI runtime lays out again, on its next frame, each piece of text it had
/// measured; text laid out later measures with the face from the start.
/// A UI runtime is told on its own owner turn, so a call made from inside one
/// UI runtime's callback reaches that UI runtime after the callback returns.
///
/// Text that does not name the family uses the font only for characters no earlier face has, so an
/// app ships a font for a script or for emoji by registering it. The faces of the system come
/// first. Private characters, as the icons of an icon font are, are drawn only for text that names
/// the family.
///
/// Faces are never removed. Called before the app starts, it checks the
/// bytes and holds them; the first window registers them as it builds the
/// app's font collection, and measures and paints with them from its first
/// frame.
///
/// The app's fonts belong to the thread that runs it. Called on another
/// thread (a worker that downloaded the bytes, say), the bytes are held for
/// an app that thread never runs: neither paint nor measurement gains the
/// face, so the two never disagree, and no scan of the host's fonts runs
/// there. Send the bytes to the app's thread and register them there.
///
/// # Errors
///
/// - [`FontRegistrationError::Font`] if the bytes hold no face; nothing is
///   added.
/// - [`FontRegistrationError::AlreadyRegistered`] if the same bytes were
///   registered before; nothing changes.
/// - [`FontRegistrationError::RuntimeBusy`] if the runtime is borrowed on
///   this thread; nothing is added.
pub fn register_font(
    font_bytes: impl Into<Cow<'static, [u8]>>,
) -> Result<(), FontRegistrationError> {
    let font_bytes: Cow<'static, [u8]> = font_bytes.into();
    APP_RUNTIME.with(|slot| {
        let runtime = slot
            .try_borrow()
            .map_err(|_| FontRegistrationError::RuntimeBusy)?;
        // Held for the first ui_runtime when the services are not resolved yet:
        // whichever ui_runtime comes first is built over the collection and
        // measures with the face from the start, and nothing is announced.
        runtime.register_font(font_bytes)
    })?;
    announce_font_change();
    Ok(())
}

/// Tells every UI runtime the runtime hosts that the app's fonts changed, if they
/// did since the last notice: a registration, or the host feed landing.
///
/// Called after a registration and at the start of every top-level owner
/// turn, where the host feed's wake leads. Each UI runtime gets
/// [`UiRuntime::fonts_changed`](crate::app::ui_runtime::UiRuntime::fonts_changed)
/// on its own owner turn: a UI runtime that is idle runs it at once, one that is
/// running (a registration from inside its own callback) after its task
/// returns. With the runtime borrowed, nothing is taken, and the next turn
/// announces the change.
pub(super) fn announce_font_change() {
    let ui_runtimes = APP_RUNTIME.with(|slot| {
        let Ok(runtime) = slot.try_borrow() else {
            return Vec::new();
        };
        if !runtime.take_font_change() {
            return Vec::new();
        }
        // No owner thread means no ui_runtime installed: a ui_runtime built later is
        // built over the collection as it is then.
        let Some(owner_thread) = runtime.loop_thread() else {
            return Vec::new();
        };
        runtime
            .installed_host
            .logical()
            .runtime_ids()
            .expect("BUG: font announcement runs outside pure publication")
            .into_iter()
            .map(|id| RuntimeDispatcher { owner_thread, id })
            .collect::<Vec<_>>()
    });
    for dispatcher in ui_runtimes {
        // Outside the runtime borrow: a ui_runtime that is idle runs the notice
        // now, one that is checked out (the caller's own) gets it queued
        // behind the running turn.
        if let Err(error) = dispatcher.fonts_changed() {
            // A ui_runtime closing or gone needs no layout.
            tracing::debug!(?dispatcher, ?error, "font change notice not delivered");
        }
    }
}

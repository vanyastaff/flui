//! The widget-facing plain-text clipboard, the seam's first capability
//! (ADR-0152).
//!
//! A widget acquires a [`ClipboardHandle`] through
//! `ctx.capability::<ClipboardCapability>()` in a lifecycle hook. The marker
//! and the handle live here because framework widgets name them; the
//! operating system's clipboard reaches the handle through a
//! [`ClipboardBackend`] that the application's provider builds over the
//! host's owner-local clipboard.

use std::{fmt, rc::Rc};

use flui_platform::capability::{
    Capability, Completion, CompletionSource, ProviderContext, Resolver,
};
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardRead,
    ClipboardWrite, ClipboardWritten, Concealment, ExpiryClearing, transfer::data::TransferPayload,
};

use super::shared_read::{SharedKeyedRead, SharedRead};

/// The clipboard capability: `ctx.capability::<ClipboardCapability>()` hands
/// out a [`ClipboardHandle`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum ClipboardCapability {}

impl Capability for ClipboardCapability {
    type Handle = ClipboardHandle;
    const NAME: &'static str = "clipboard";
}

/// The operating system's plain-text clipboard as a handle reaches it.
///
/// Owner-local. A backend answers a read through its [`Resolver`] when the
/// operating system answers: at once where the clipboard reads
/// synchronously, later where it does not (the web, Wayland). It never calls
/// back into the handle.
pub trait ClipboardBackend: 'static {
    /// Read the clipboard's text and answer `answer`: `Ok(None)` when it
    /// holds no text, a [`ClipboardError`](flui_platform::ClipboardError)
    /// when the host could not read it. The handle asks one read at a time
    /// and shares its answer with every reader that asked meanwhile.
    fn read_text(&self, answer: Resolver<ClipboardRead>);

    /// Read the first format in `ask` that the clipboard holds, enforcing
    /// `ask.limits()` before copying (ADR-0312 §7).
    ///
    /// Default body answers [`ClipboardFormat::Text`] from
    /// [`read_text`](Self::read_text) and `Ok(None)` for every other format so
    /// plain-text backends keep compiling.
    fn read(
        &self,
        ask: ClipboardAsk,
        answer: Resolver<ClipboardPayloadRead>,
        completions: &CompletionSource,
    ) {
        if !ask.formats().contains(&ClipboardFormat::Text) {
            let _ = answer.resolve(Ok(None));
            return;
        }
        let limits = ask.limits();
        let (text_done, text_answer) = completions.pending::<ClipboardRead>();
        let mut answer = Some(answer);
        text_done.on_complete(move |outcome| {
            let Some(answer) = answer.take() else {
                return;
            };
            if let Ok(read) = outcome {
                let mapped = match read {
                    Ok(Some(text)) => match limits.enforce(text.len() as u64) {
                        Ok(()) => Ok(Some(TransferPayload::Text(text.to_string()))),
                        Err(_) => Err(ClipboardError::TooLarge),
                    },
                    Ok(None) => Ok(None),
                    Err(err) => Err(err),
                };
                let _ = answer.resolve(mapped);
            }
        });
        self.read_text(text_answer);
    }

    /// Replace the clipboard's text with `write`'s, kept out of the
    /// clipboard's history and cloud sync when it is
    /// [`concealed`](ClipboardWrite::concealed) as far as
    /// [`concealment`](Self::concealment) says (ADR-0152 §6), and answer
    /// `answer` once the clipboard holds it or the host gave up
    /// (ADR-0337). Dropping `answer` unanswered abandons the write.
    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>);

    /// What this host does with a concealed write. Constant for a backend.
    fn concealment(&self) -> Concealment;

    /// What this host does with an
    /// [expiring](ClipboardWrite::expires_after) write: whether the entry is
    /// cleared at its time and when the session locks, if the clipboard
    /// still holds it then (ADR-0363). Constant for a backend.
    fn expiry_clearing(&self) -> ExpiryClearing;
}

/// Widget-facing plain-text clipboard for one presentation.
///
/// Owner-thread (`!Send`), cheap to clone. A read answers with a
/// [`Completion`], which settles at an owner turn after the operating system
/// answers, so a caller reads the same way where the clipboard reads
/// synchronously and where it does not.
#[derive(Clone)]
pub struct ClipboardHandle {
    backend: Rc<dyn ClipboardBackend>,
    completions: CompletionSource,
    /// The read in flight of every handle of this UI runtime.
    reads: Rc<ClipboardReads>,
}

impl ClipboardHandle {
    /// A handle over `backend` for the acquisition `ctx`: its reads settle
    /// through the UI runtime's completions, and share the read in flight
    /// with every other handle of that runtime.
    #[must_use]
    pub fn new(backend: impl ClipboardBackend, ctx: &ProviderContext<'_>) -> Self {
        Self {
            backend: Rc::new(backend),
            completions: ctx.completions().clone(),
            reads: ctx.runtime_local::<ClipboardReads>(),
        }
    }

    /// Replace the clipboard's text with `write`'s; a
    /// [`concealed`](ClipboardWrite::concealed) write is kept out of the
    /// clipboard's history and cloud sync as far as
    /// [`concealment`](Self::concealment) says (ADR-0152 §6).
    ///
    /// The completion settles at an owner turn once the clipboard holds the
    /// text, or with the [`ClipboardError`](flui_platform::ClipboardError)
    /// the host gave up with: another application held the clipboard past
    /// the host's patience, a concealed write could not be marked, the
    /// platform refused the write (ADR-0337). A caller that has nothing to
    /// undo when a write fails (a copy) may drop it; one that does (a cut,
    /// which deletes what it wrote) waits for it.
    pub fn write(&self, write: ClipboardWrite) -> Completion<ClipboardWritten> {
        self.reads.text.changed();
        self.reads.rich.changed();
        let (completion, answer) = self.completions.pending();
        // The backend may be an application's. A panic in it is not
        // contained here: it unwinds through `write` to the caller, and the
        // completion, dropped on the way, waits for nothing.
        self.backend.write(write, answer);
        completion
    }

    /// Replace the clipboard's text: `write(ClipboardWrite::text(text))`.
    pub fn write_text(&self, text: impl Into<String>) -> Completion<ClipboardWritten> {
        self.write(ClipboardWrite::text(text))
    }

    /// What this host does with a [`concealed`](ClipboardWrite::concealed)
    /// write, so an app can tell its user before it copies a secret the host
    /// can only write as an ordinary entry.
    #[must_use]
    pub fn concealment(&self) -> Concealment {
        self.backend.concealment()
    }

    /// What this host does with an
    /// [expiring](ClipboardWrite::expires_after) write, so an app can tell
    /// its user whether a secret it copies clears itself at its time and
    /// when the session locks, or stays until something replaces it.
    #[must_use]
    pub fn expiry_clearing(&self) -> ExpiryClearing {
        self.backend.expiry_clearing()
    }

    /// Read the clipboard's text: `Ok(None)` when it holds none, an error
    /// when the host could not read it.
    ///
    /// Reads asked while one is in flight join it and get the same answer,
    /// one shared copy of the text (ADR-0152 §5).
    ///
    /// The completion settles at an owner turn after the operating system
    /// answers, never inside this call.
    pub fn read_text(&self) -> Completion<ClipboardRead> {
        self.reads
            .text
            .read(&self.completions, |answer| self.backend.read_text(answer))
    }

    /// Read the first format in `ask` that the clipboard holds, enforcing
    /// `ask.limits()` before copying (ADR-0312 §7).
    ///
    /// Reads asked with the exact same `ask` (formats and limits) while one is
    /// in flight share a single host read; a write ends sharing.
    pub fn read(&self, ask: ClipboardAsk) -> Completion<ClipboardPayloadRead> {
        self.reads.rich.read(ask, &self.completions, |ask, answer| {
            self.backend.read(ask, answer, &self.completions);
        })
    }
}

impl fmt::Debug for ClipboardHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClipboardHandle").finish_non_exhaustive()
    }
}

/// The slots of clipboard reads in flight a UI runtime keeps
/// (ADR-0152 §5, ADR-0312 §7).
#[derive(Default)]
struct ClipboardReads {
    text: SharedRead,
    rich: SharedKeyedRead<ClipboardAsk, ClipboardPayloadRead>,
}

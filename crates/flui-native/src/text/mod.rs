//! Text input and the system text size: the feature's model beside one module
//! per platform (ADR-0151 §10).
//!
//! The model is what more than one platform uses: `ime`, what the Android
//! and web hosts mirror of a focused field (its text with a protected field
//! masked, and the one edit between two versions of it), `mirror_host`, how
//! every host but Windows moves the input method between fields, over the
//! `host_queue` of requests made inside a store call, `sizing`, the native
//! text size an owner captures for a presentation, and [`TextInput`], the
//! text position of a host's table. Beside it:
//!
//! - `windows`: the Text Services Framework (`tsf`), which reads the focused
//!   field's store, and the screen geometry its input methods are placed by;
//! - `apple`: the store host AppKit's `NSTextInputClient` (`macos`) and
//!   UIKit's `UITextInput` responder serve the focused field through, and
//!   UIKit's Dynamic Type sizing (`ios`);
//! - `android`: `FluiView`'s editor, which mirrors the focused field, and
//!   the system font scale;
//! - `web`: the browser's `EditContext` or a hidden textarea, which mirrors
//!   the focused field;
//! - `headless`: the recording double of IME requests.
//!
//! The model's `ime` is built for the two hosts that mirror a field and for
//! tests. The key a backend's input method owns is the input feature's
//! (`input::android::keys`, `input::web::keys`), which the backend conformance
//! table in `tests/` decodes with. Each platform module is built for its own
//! target; Android's `ime` and `sizing`, the web's `ime` and the whole of
//! `windows` for tests too, which check their pure halves on every host.

use std::rc::Rc;

use flui_platform::PlatformTextInput;
use flui_platform::text::store::TextStoreHost;

use crate::host::{Absent, position};

pub(crate) mod android;
#[cfg(any(apple_host, test, feature = "testing"))]
pub(crate) mod apple;
#[cfg(feature = "testing")]
#[doc(hidden)]
pub mod conformance;
pub(crate) mod headless;
#[cfg(any(native_loop, test, feature = "testing"))]
pub(crate) mod host_queue;
#[cfg(any(
    target_os = "android",
    target_arch = "wasm32",
    test,
    feature = "testing"
))]
#[cfg_attr(
    not(any(target_os = "android", target_arch = "wasm32", test)),
    allow(
        dead_code,
        reason = "off Android and the Web only the conformance table's mirror reaches it"
    )
)]
pub(crate) mod ime;
#[cfg(any(linux_host, test))]
pub(crate) mod linux;
#[cfg(any(mirrored_text, test, feature = "testing"))]
pub(crate) mod mirror_host;
// Every host that commits a composition in place: TSF, the web and Android
// mirrors, AppKit and UIKit, the Wayland text input.
#[cfg(any(native_loop, test, feature = "testing"))]
pub(crate) mod refusal;
pub(crate) mod sizing;
pub(crate) mod web;
#[cfg(any(windows, test, feature = "testing"))]
#[cfg_attr(
    not(any(windows, test)),
    allow(
        dead_code,
        reason = "off Windows only the conformance table's TSF document reaches it"
    )
)]
pub(crate) mod windows;

/// What the window's field makes of a hardware key: whether the system's
/// keyboard types into one now.
#[cfg(any(target_os = "ios", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "each case is a rule of its own for every key"
)]
pub enum KeyboardField {
    /// No field has the keyboard.
    None,
    /// The keyboard types into the focused field.
    Served,
    /// It does, and an input method holds marked text there.
    Composing,
}

/// What one window holds of the text feature, made by its table's text
/// position (ADR-0151 §3, [`host::Text`](crate::host::Text)): the window
/// hands out what it answers through the contract's accessors
/// (`PlatformWindow::text_input`, `HostWindow::text_store_host`,
/// `HostWindow::capture_text_sizing`) and tells it when the window goes.
///
/// A platform's text input reaches the focused field in one of two ways,
/// [`WindowTextInput`]'s variants; [`Absent`] hands out none. Where the text
/// feature keeps a window's state itself, keyed by the window's identity, this
/// is the window's handle to it.
pub trait TextInput: std::any::Any {
    /// What the window hands out for text input; `None` where the platform
    /// has none. A store host is owner-thread state: read on that thread.
    fn window_text_input(&self) -> Option<WindowTextInput>;

    /// Acquire the window's native text-size converter, on its owner thread
    /// (`HostWindow::capture_text_sizing`).
    ///
    /// # Errors
    /// What [`crate::TextSizingCaptureError`] says: the wrong thread, a
    /// withdrawn presentation, a failed native capture.
    fn capture_sizing(
        &self,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError>;

    /// What was captured of the window's text size no longer holds (its
    /// configuration changed, its surface came or went): the next capture
    /// reads it again.
    fn invalidate_sizing(&self);

    /// No capture is handed out until the window can present again (the
    /// platform is quitting). Any thread.
    fn fence_sizing(&self);

    /// The window is going away, on its owner thread: what the text input
    /// put on it (an editor, a field the input method edits) is detached. A
    /// later call is a no-op.
    fn detach(&self);

    /// The window is on the screen: a field that had the page's focus before that takes the
    /// keyboard now.
    #[cfg(target_os = "ios")]
    fn window_shown(&self) {}

    /// Whether the hardware key given to the system's keyboard next ends its
    /// composition, whose line break or tab is no text then.
    #[cfg(target_os = "ios")]
    fn composition_ends(&self, _ends: bool) {}

    /// Whether the system's keyboard types into a field of the window now, on
    /// the main thread.
    #[cfg(target_os = "ios")]
    fn keyboard_field(&self) -> KeyboardField {
        KeyboardField::None
    }

    /// The window's text as the Wayland seats' text inputs reach it;
    /// `None` for every other platform's.
    #[cfg(wayland_host)]
    fn seat_text(self: Rc<Self>) -> Option<Rc<dyn crate::owner::linux::wayland::SeatWindowText>> {
        None
    }

    /// The window's text as the X11 loop's input method reaches it; `None`
    /// for every other platform's.
    #[cfg(x11_host)]
    fn x11_text(self: Rc<Self>) -> Option<Rc<dyn crate::owner::linux::x11::X11WindowText>> {
        None
    }
}

/// How a window's text input reaches the focused field.
#[expect(
    clippy::exhaustive_enums,
    reason = "the window drives each input model, and a `_` arm would leave a field without text input"
)]
pub enum WindowTextInput {
    /// The field tells the input method whether it may compose and where its
    /// caret is: the headless host.
    Ime(Rc<dyn PlatformTextInput>),
    /// The platform reads the field's store (TSF, AppKit, UIKit) or mirrors it into an
    /// editor of its own (Android's `FluiView`, the browser's `EditContext` or
    /// textarea), and the window serves the field through this host.
    Store(Rc<dyn TextStoreHost>),
}

impl WindowTextInput {
    /// The IME requests' receiver, for `PlatformWindow::text_input`; `None`
    /// for a store host.
    #[must_use]
    pub fn ime(self) -> Option<Rc<dyn PlatformTextInput>> {
        match self {
            Self::Ime(input) => Some(input),
            Self::Store(_) => None,
        }
    }

    /// The store host, for `HostWindow::text_store_host`; `None` for an IME
    /// requests' receiver.
    #[must_use]
    pub fn store_host(self) -> Option<Rc<dyn TextStoreHost>> {
        match self {
            Self::Ime(_) => None,
            Self::Store(host) => Some(host),
        }
    }
}

impl std::fmt::Debug for WindowTextInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Ime(_) => "WindowTextInput::Ime",
            Self::Store(_) => "WindowTextInput::Store",
        })
    }
}

impl TextInput for Absent<position::Text> {
    fn window_text_input(&self) -> Option<WindowTextInput> {
        None
    }

    fn capture_sizing(
        &self,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        Ok(crate::TextSizingCaptureState::Unsupported)
    }

    fn invalidate_sizing(&self) {}

    fn fence_sizing(&self) {}

    fn detach(&self) {}
}

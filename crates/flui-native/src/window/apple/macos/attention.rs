//! The AppKit calls of `WindowCommand::Activate` while the application is not
//! in front: the request to bring it forward, and the request for attention
//! made once the system had time to answer (`window::apple::activation`
//! decides which request and whether the attention is still owed).
//!
//! The request for attention bounces the Dock icon once
//! (`NSInformationalRequest`), and the application coming forward cancels
//! it. winit's `UserAttentionType::Informational` and GLFW's
//! `glfwRequestWindowAttention` make the same request of AppKit, and winit
//! maps it to the flash the Win32 host gives this command
//! (`FLASHW_TRAY | FLASHW_TIMERNOFG`).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};

use super::MainWeakWindow;
use crate::owner::apple::macos::{exec_after_on_owner, owner_queue};
use crate::version::gate::Since;
use crate::window::apple::activation::{AttentionTicket, CooperativeActivation};

/// How long AppKit has before the window asks for attention instead of the
/// application coming forward. No grant of the request has been timed (a
/// yield between two unbundled processes is not honoured); the hand-over of
/// the front from another application made this one active within the wait
/// in every run of `appkit_window`.
const ANSWER_WAIT: Duration = Duration::from_millis(250);

/// The target of the line written when the window asks for attention, with
/// the identifier AppKit answered (0 for every informational request in the
/// runs on macOS 27.0, where a critical one got an identifier).
const LOG: &str = "flui.window.activation";

/// Ask AppKit to bring `app` forward: `activate` where `cooperative` proves
/// the system has it, `activateIgnoringOtherApps:` with `NO` otherwise.
pub(super) fn request(app: &NSApplication, cooperative: Option<Since<CooperativeActivation>>) {
    match cooperative {
        Some(proof) => activate(app, proof),
        None => {
            #[expect(
                deprecated,
                reason = "the request before macOS 14, where `activate` does not exist"
            )]
            app.activateIgnoringOtherApps(false);
        }
    }
}

/// `NSApplication.activate`, which exists from macOS 14 on.
fn activate(app: &NSApplication, _: Since<CooperativeActivation>) {
    app.activate();
}

/// After [`ANSWER_WAIT`], ask for the user's attention if `ticket` is still
/// owed (no newer `Activate`, the application has not come forward, the
/// window was not put away), the window is open and the application is still
/// behind.
pub(super) fn ask_when_due(window: Arc<MainWeakWindow>, ticket: AttentionTicket) {
    exec_after_on_owner(owner_queue(), ANSWER_WAIT, move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some(window) = window.upgrade() else {
            return;
        };
        if window.closed.load(Ordering::SeqCst) || !window.attention.borrow_mut().take_due(ticket) {
            return;
        }
        let app = NSApplication::sharedApplication(main);
        if app.isActive() {
            return;
        }
        let request = app.requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
        tracing::debug!(
            target: LOG,
            request,
            "the activation was refused: the Dock icon asks for the user's attention"
        );
    });
}

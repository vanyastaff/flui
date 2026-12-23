//! What `WindowCommand::Activate` asks of AppKit while the application is not
//! in front: to bring the application forward as the system allows, and the
//! user's attention where it does not.
//!
//! AppKit answers an activation request with no result. From macOS 14 the
//! system grants `activate` only when the application in front yields to this
//! one or none is in front, and `activateIgnoringOtherApps:` with `NO`, the
//! call before it, refuses while another application is active. So the
//! window looks again after [`ACTIVATION_ANSWER`] and, with the application
//! still behind, asks for the user's attention: the Dock icon bounces once
//! (`NSInformationalRequest`), and the application coming forward cancels
//! the request. The window itself is ordered front within the application
//! either way and takes the keyboard only once the application is active.
//!
//! winit's `UserAttentionType::Informational` and GLFW's
//! `glfwRequestWindowAttention` make the same request of AppKit, and winit
//! maps it to the flash the Win32 host gives this command
//! (`FLASHW_TRAY | FLASHW_TIMERNOFG`).

use std::sync::Arc;
use std::time::Duration;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};

use super::MainWeakWindow;
use crate::owner::apple::macos::{exec_after_on_owner, owner_queue};
use crate::version::gate::apple::MacOSVersion;
use crate::version::gate::{Gate, Since};

/// How long AppKit has to bring the application forward before the window
/// asks for the user's attention instead. A granted request makes the
/// application active within a turn or two of the main run loop.
pub(super) const ACTIVATION_ANSWER: Duration = Duration::from_millis(250);

/// The target of the line written when the window asks for attention.
const LOG: &str = "flui.window.activation";

/// `NSApplication.activate` (macOS 14), the request the system grants only
/// when the application in front yields. Before it the request is
/// `activateIgnoringOtherApps:` with `NO`, which the system grants only while
/// no other application is active.
#[derive(Debug, Clone, Copy)]
struct CooperativeActivation;

impl Gate for CooperativeActivation {
    type Version = MacOSVersion;
    const SINCE: u64 = MacOSVersion::new(14, 0, 0).rank();
}

/// Ask AppKit to bring `app` forward, by the call `version` has; a version
/// not known yet (a window not bound to the displays) asks by the older one.
pub(super) fn request(app: &NSApplication, version: Option<MacOSVersion>) {
    match version.and_then(MacOSVersion::since::<CooperativeActivation>) {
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

/// After [`ACTIVATION_ANSWER`], ask for the user's attention unless the
/// application came forward meanwhile or `window` closed.
pub(super) fn ask_attention_unless_activated(window: Arc<MainWeakWindow>) {
    exec_after_on_owner(owner_queue(), ACTIVATION_ANSWER, move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        if window.upgrade().is_none() {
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

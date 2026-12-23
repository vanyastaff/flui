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

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};

use crate::owner::apple::NativeOwner;
use crate::owner::apple::macos::{exec_after_on_owner, owner_queue};
use crate::version::gate::Since;
use crate::window::apple::activation::{AttentionTicket, Cooperative, PendingAttention};

/// How long AppKit has before the application asks for attention instead of
/// coming forward. No grant of the request has been timed (a yield between
/// two unbundled processes is not honoured); the hand-over of the front from
/// another application made this one active within the wait in every run of
/// `appkit_window`.
const ANSWER_WAIT: Duration = Duration::from_millis(250);

/// The target of the line written when the application asks for attention,
/// with the kind of request and the identifier AppKit answered.
const LOG: &str = "flui.window.activation";

/// The request for attention a refused `Activate` makes: one bounce of the
/// Dock icon, which the application coming forward cancels.
const REQUEST: NSRequestUserAttentionType = NSRequestUserAttentionType::InformationalRequest;

/// Ask AppKit to bring `app` forward: `activate` where `cooperative` proves
/// the system has it, `activateIgnoringOtherApps:` with `NO` otherwise.
pub(super) fn request(app: &NSApplication, cooperative: Option<Since<Cooperative>>) {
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
fn activate(app: &NSApplication, _: Since<Cooperative>) {
    app.activate();
}

/// After [`ANSWER_WAIT`], ask for the user's attention if `ticket` is still
/// the one owed (no newer `Activate`, the application has not come forward,
/// a window that asked is still out) and the application is still behind.
/// The follow-up reaches the application's `attention`, not the window that
/// asked, so a window put away meanwhile leaves the others' claim standing.
pub(super) fn ask_when_due(
    attention: &Rc<RefCell<PendingAttention>>,
    main: MainThreadMarker,
    ticket: AttentionTicket,
) {
    let attention = NativeOwner::new(Rc::downgrade(attention), main);
    exec_after_on_owner(owner_queue(), ANSWER_WAIT, move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some(attention) = attention.get(main).upgrade() else {
            return;
        };
        if !attention.borrow_mut().take_due(ticket) {
            return;
        }
        let app = NSApplication::sharedApplication(main);
        if app.isActive() {
            return;
        }
        let request = app.requestUserAttention(REQUEST);
        tracing::debug!(
            target: LOG,
            kind = kind_name(REQUEST),
            request,
            "the activation was refused: the Dock icon asks for the user's attention"
        );
    });
}

/// The name the log line gives a request of `kind`.
fn kind_name(kind: NSRequestUserAttentionType) -> &'static str {
    if kind == NSRequestUserAttentionType::InformationalRequest {
        "informational"
    } else if kind == NSRequestUserAttentionType::CriticalRequest {
        "critical"
    } else {
        "unknown"
    }
}

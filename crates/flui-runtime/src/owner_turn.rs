//! The steps of an owner turn that answer the platform's and the
//! application's requests to end something: a window's close, the
//! application's quit and the user's session end (ADR-0259, ADR-0260,
//! ADR-0350).
//!
//! Every host runs them through this module: `flui-app`'s runners and
//! `flui-testing`'s headless host register their presentations with one
//! [`CloseRequestRouter`], keep a quit in a [`QuitRequest`] and answer the
//! session's end through a [`SessionEnd`], so a headless test proves the
//! order a runner keeps. What differs between hosts is what a step does to
//! the host's own state (writing the documents, tearing a runtime down,
//! holding a phone's process), which a host supplies through
//! [`SessionEndHost`]; which steps run, in which order and with which
//! budget is decided here, once.
//!
//! The closes a platform lets an application refuse are
//! [`close_vetoes`]'s, the same on every host for the
//! [`WindowSystem`] it names.

mod close;
mod quit;
mod session_end;

pub use close::{
    ClosePublication, CloseRequest, CloseRequestError, CloseRequestHandler, CloseRequestRouter,
    CloseResponse, PreparedCloseRequest,
};
pub use quit::{
    QuitAnswered, QuitConsultation, QuitFinished, QuitRequest, QuitVerdict, SettledStep,
    settled_steps,
};
pub use session_end::{NoticeDelivery, SessionEnd, SessionEndHost, SessionEndStep};

use flui_platform::{SessionEndSupport, TargetPlatform};
use flui_view::CloseReason;

use crate::window_system::WindowSystem;

/// The closes a host's `windows` let the application refuse, where its
/// platform reported that it lets the session end with `support` (`None` for
/// a host with no platform installed). Every host builds its UI runtimes and
/// registers its close handlers from this one answer: a runner with its own
/// window system and the support its platform reports, a headless host with
/// what its primary window plays.
///
/// A desktop's window system asks before a window closes, for the user and
/// for the program; Android's, iOS's and the browser's never do, so neither
/// is refusable there. A close through a window's handle
/// ([`CloseReason::Owner`]) never passes the window system: the framework
/// starts it, so every host lets a window refuse it. A close the user asks
/// through the handle (`WindowHandle::request_user_close`, a drawn close
/// button) is a [`CloseReason::User`] close, refusable where the window
/// system asks for the user's and not on a phone or in a browser. The
/// session's end is refusable only where the platform holds the session for
/// a block (Windows, macOS); one that only delays it (logind) or only tells
/// cannot be refused, so a guard's holds never refuse it there, and a browser's
/// page only tells, whatever was reported
/// ([`WindowSystem::session_end_support`]).
#[must_use]
pub fn close_vetoes(windows: WindowSystem, support: Option<SessionEndSupport>) -> Vec<CloseReason> {
    let windows_ask = match windows {
        WindowSystem::Platform(platform) => {
            !matches!(platform, TargetPlatform::Android | TargetPlatform::iOS)
        }
        WindowSystem::Browser => false,
    };
    let mut vetoes = Vec::with_capacity(4);
    if windows_ask {
        vetoes.push(CloseReason::User);
    }
    // The framework starts an owner's close itself, so a window refuses it
    // on every window system.
    vetoes.push(CloseReason::Owner);
    if windows_ask {
        vetoes.push(CloseReason::Program);
    }
    if windows.session_end_support(support) == Some(SessionEndSupport::Hold) {
        vetoes.push(CloseReason::SessionEnd);
    }
    vetoes
}

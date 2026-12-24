//! What a trace keeps of the window a command is about: the elements it publishes and its pixels, as
//! the command is sent and after it (ADR-0241 §2).
//!
//! A look is the driver's own reading, no row of the trace, as the locators beside a handle are. The
//! app may refuse any part of it, and the command goes on: the trace then holds the rest.

use std::time::Duration;

use flui_protocol::method::{
    self, Method as _, MethodEffect, WaitFrames, WaitSettled, WaitUntil, WindowList,
    WindowScreenshot, WindowSnapshot,
};
use flui_protocol::session::Empty;
use flui_protocol::tree::{ReadParams, WindowId};
use flui_protocol::window::ScreenshotParams;
use serde::Serialize;
use serde_json::Value;

use super::format::Shown;
use crate::driver::{Driver, received};
use crate::error::{Awaited, Error, Result};
use crate::pixels::Image;

/// The longest the app has to answer each part of a look: a trace holds a session up by no more.
const BUDGET: Duration = Duration::from_secs(2);

/// Whether a call to `method` acts on what a window shows.
pub(crate) fn acts(method: &str) -> bool {
    method::find(method).is_some_and(|row| row.effect == MethodEffect::Acts)
}

/// Whether a window is looked at after `method` came to `outcome`: where it acts, waits or failed. A
/// reading that succeeded holds what it found, and left the window as the row before it says.
fn is_looked_at_after<T>(method: &str, outcome: &Result<T>) -> bool {
    let waits = || [WaitFrames::NAME, WaitSettled::NAME, WaitUntil::NAME].contains(&method);
    match outcome {
        Ok(_) => acts(method) || waits(),
        // An app that left the command unanswered would leave the look so too.
        Err(Error::Timeout { awaited, .. }) => *awaited != Awaited::Agent,
        Err(_) => true,
    }
}

impl Driver {
    /// What the window a command is about shows as the command is sent, `named` by it or not; `None`
    /// where the trace's last look says that already.
    pub(crate) fn look_before(&mut self, named: Option<WindowId>) -> Option<Shown> {
        let (window, tree) = self.published(named)?;
        let trace = self.tracing()?;
        let tree = trace.keep_tree(tree);
        if trace.showed_last(window, tree.as_deref()) {
            return None;
        }
        self.keep_look(window, tree)
    }

    /// What the window that `method` is about shows once it came to `outcome`, if that is looked at.
    pub(crate) fn look_after<T>(
        &mut self,
        named: Option<WindowId>,
        method: &str,
        outcome: &Result<T>,
    ) -> Option<Shown> {
        if !is_looked_at_after(method, outcome) {
            return None;
        }
        let (window, tree) = self.published(named)?;
        let tree = self.tracing()?.keep_tree(tree);
        self.keep_look(window, tree)
    }

    /// The elements of the window a command is about: the one it `named`, else the trace's, else the
    /// app's first.
    fn published(&mut self, named: Option<WindowId>) -> Option<(WindowId, Value)> {
        let home = self.tracing()?.window();
        for window in [named, home].into_iter().flatten() {
            match self.look_at::<WindowSnapshot>(ReadParams::new(window)) {
                Ok((tree, _)) => return Some((window, tree)),
                // It closed, as a dialog does at the tap of its button.
                Err(Error::Gone { .. } | Error::NotFound { .. }) => {}
                Err(_) => return None,
            }
        }
        let (listed, _) = self.look_at::<WindowList>(Empty {}).ok()?;
        let first = *received::<WindowList>(listed, None).ok()?.windows.first()?;
        let first_read = self.look_at::<WindowSnapshot>(ReadParams::new(first));
        first_read.ok().map(|(tree, _)| (first, tree))
    }

    /// Keeps the pixels of `window`, whose elements are kept as `tree`.
    fn keep_look(&mut self, window: WindowId, tree: Option<String>) -> Option<Shown> {
        let picture = if self.tracing()?.keeps_captures() {
            self.picture_of(window)
        } else {
            None
        };
        Some(self.tracing()?.keep_look(window, tree, picture))
    }

    /// The pixels of `window`, where the app gives them: one in process draws none, and a covered
    /// window may have kept none.
    fn picture_of(&mut self, window: WindowId) -> Option<Image> {
        let (shot, pixels) = self
            .look_at::<WindowScreenshot>(ScreenshotParams::new(window))
            .ok()?;
        let shot = received::<WindowScreenshot>(shot, pixels).ok()?;
        Image::of_screenshot(shot).ok()
    }

    /// Reads `M` for a look, with the bytes that followed the answer.
    fn look_at<M: method::Method<Params: Serialize>>(
        &mut self,
        params: M::Params,
    ) -> Result<(Value, Option<Vec<u8>>)> {
        if !self.serves(M::NAME) {
            return Err(Error::not_supported(
                M::NAME,
                format!("the app's agent does not serve `{}`", M::NAME),
            ));
        }
        let params = serde_json::to_value(params)
            .map_err(|error| Error::invalid_argument(error.to_string()))?;
        let reply = self.agent_reply_within(M::NAME, true, params, BUDGET)?;
        Ok((reply.result, reply.payload))
    }
}

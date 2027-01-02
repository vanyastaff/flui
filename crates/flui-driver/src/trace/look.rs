//! What a trace keeps of the window a command is about: the elements it publishes and its pixels, as
//! the command is sent and after it (ADR-0241 §2).
//!
//! A look is the driver's own reading, no row of the trace, as the locators beside a handle are. The
//! app may refuse any part of it, and the command goes on: the trace then holds the rest, and which
//! window it was.

use std::time::Duration;

use flui_protocol::method::{
    self, Method as _, WaitFrames, WaitSettled, WaitUntil, WindowList, WindowScreenshot,
    WindowSnapshot,
};
use flui_protocol::session::Empty;
use flui_protocol::snapshot::SNAPSHOT_NODES;
use flui_protocol::tree::{ReadParams, ReadQuery, WindowId};
use flui_protocol::window::ScreenshotParams;
use serde::Serialize;
use serde_json::Value;

use super::format::WindowEvidence;
use crate::driver::{Driver, received};
use crate::error::{AwaitedCondition, Error, Result};
use crate::pixels::Image;

/// The longest the app has to answer each part of a look: a trace holds a session up by no more.
const BUDGET: Duration = Duration::from_secs(2);

/// Whether a call to `method` changes what a window shows.
pub(crate) fn acts(method: &str) -> bool {
    method::find(method).is_some_and(|row| row.effect.changes_app())
}

/// Whether a call to `method` that succeeded may have left its window otherwise: it acts, or let the app
/// go on. A reading holds what it found, and left the window as the row before it says.
fn is_looked_at_after(method: &str) -> bool {
    acts(method) || [WaitFrames::NAME, WaitSettled::NAME, WaitUntil::NAME].contains(&method)
}

/// Whether the app left a command unanswered, and what it did of it is not known.
fn is_unanswered(error: &Error) -> bool {
    matches!(error, Error::Timeout { awaited, .. } if *awaited == AwaitedCondition::Agent)
}

impl Driver {
    /// What the window a command is about shows as the command is sent, `named` by it or not; `None`
    /// where that is what the trace's last look found.
    pub(crate) fn look_before(&mut self, named: Option<WindowId>) -> Option<WindowEvidence> {
        let last = self.tracing()?.showed_last();
        self.look_at_window(named)
            .filter(|window_evidence| Some(window_evidence) != last.as_ref())
    }

    /// What the window that `method` is about shows once it came to `outcome`, if that is looked at.
    /// That is the window the command `named`, or the one of the element it found.
    pub(crate) fn look_after(
        &mut self,
        named: Option<WindowId>,
        method: &str,
        outcome: std::result::Result<&Value, &Error>,
    ) -> Option<WindowEvidence> {
        let window = match outcome {
            Ok(_) if !is_looked_at_after(method) => return None,
            Ok(answer) => named.or_else(|| self.tracing()?.window_answered_by(method, answer)),
            // The look would be left unanswered too. The row says that nobody looked, so that what the
            // command did after all is not put down to the next one.
            Err(error) if is_unanswered(error) => return self.look_missed(named),
            Err(_) => named,
        };
        self.look_at_window(window)
    }

    /// Whether the windows are looked at: not where the app publishes no elements at all, nor where the
    /// trace holds nothing more.
    fn looks(&mut self) -> bool {
        self.serves(WindowSnapshot::NAME) && self.tracing().is_some_and(|trace| !trace.has_failed())
    }

    /// The window a command is about, of which nothing is known now.
    fn look_missed(&mut self, named: Option<WindowId>) -> Option<WindowEvidence> {
        if !self.looks() {
            return None;
        }
        let trace = self.tracing()?;
        let last = trace
            .showed_last()
            .map(|window_evidence| window_evidence.window);
        let window = named.or(last).or(trace.window())?;
        Some(trace.keep_look(window, None, None))
    }

    /// The window a command is about, as it is now.
    fn look_at_window(&mut self, named: Option<WindowId>) -> Option<WindowEvidence> {
        if !self.looks() {
            return None;
        }
        let Some((window, tree)) = self.published(named) else {
            return self.look_missed(named);
        };
        // One whose elements did not come in time is not waited for a second time.
        let picture = if tree.is_some() && self.tracing()?.keeps_captures() {
            self.picture_of(window)
        } else {
            None
        };
        let trace = self.tracing()?;
        let tree = tree.and_then(|tree| trace.keep_tree(tree));
        Some(trace.keep_look(window, tree, picture))
    }

    /// The window a command is about: the one it `named`, else the trace's, else the app's first. With
    /// its elements, where it gave them. None while the app has no window.
    fn published(&mut self, named: Option<WindowId>) -> Option<(WindowId, Option<Value>)> {
        let home = self.tracing()?.window();
        for window in [named, home].into_iter().flatten() {
            match self.elements_of(window) {
                Ok(tree) => return Some((window, Some(tree))),
                // It closed, as a dialog does at the tap of its button.
                Err(Error::Gone { .. } | Error::NotFound { .. }) => {}
                Err(_) => return Some((window, None)),
            }
        }
        let listed = self.look_at::<WindowList>(Empty {}).ok();
        let listed = listed.and_then(|(listed, _)| received::<WindowList>(listed, None).ok());
        let first = *listed?.windows.first()?;
        Some((first, self.elements_of(first).ok()))
    }

    /// The elements `window` publishes, as many as two of its trees are compared by: a window may hold
    /// more than an answer has room for.
    fn elements_of(&mut self, window: WindowId) -> Result<Value> {
        let query = ReadQuery::new().max_nodes(SNAPSHOT_NODES);
        let read = self.look_at::<WindowSnapshot>(ReadParams::new(window).query(query));
        read.map(|(tree, _)| tree)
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

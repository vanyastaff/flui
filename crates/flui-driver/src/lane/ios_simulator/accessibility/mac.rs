//! The Mac's half of [`HostAccessibility`]: the windows on screen of the device's title, and the
//! accessibility client's calls (`lane::ax`) as the pure read asks them (`tree::read_screen`:
//! the screen search, the walk of its elements and the frame read again after it, which the
//! tests drive over their own trees).
//!
//! The Simulator's process is not looked up by name: Simulator.app hosts the device's window
//! before Xcode 27 and DeviceHub from it, and AppKit reports DeviceHub's process id as -1. The
//! window server lists the owner of every window on screen with its real process id, so each owner
//! is asked, within [`PROBE_TIMEOUT_SECONDS`], for its windows of the device's title. Every
//! element the read then asks is given the client's deadline (`ax::MESSAGING_TIMEOUT_SECONDS`) of
//! its own, since whether an element takes its application's timeout is not documented, and
//! carries what it was given ([`TimedElement`]): a timeout names the deadline of the element its
//! call was asked of, or says that element refused it. A failure while the process is no longer
//! trusted is the permission taken back, wherever it comes (`accessibility::read_failure`), and a
//! parent that went away mid-read leaves its children unread (`ax::child_at` answers
//! `ProviderError::Gone`). A window's identity texts are copied one unit past
//! `accessibility::IDENTITY_TEXT_LIMIT`, never through the outline's cut, so the pure
//! `window_identity` reads each whole or tells it is longer.
#![expect(
    unsafe_code,
    reason = "the window list's C call and its constant keys, read as CGWindow.h types them"
)]

use std::time::Duration;

use objc2_application_services::AXUIElement;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFIndex, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowLayer,
    kCGWindowOwnerPID,
};

use super::{
    HostAccessibility, HostScreen, IDENTITY_TEXT_LIMIT, PointFrame, ScreenElement, ScreenRequest,
    ScreenSource, ScreenWalk, pressed, read_failure, untrusted,
};
use crate::error::{Error, Result};
use crate::lane::ax;
use crate::lane::ios_simulator::tree::{self, WindowFacts, WindowTree};
use crate::lane::walk::ProviderError;

/// How long an owner of a window on screen may take to list its windows, in seconds: the probe
/// asks every one, and a hung app must not hold the read for the client's whole timeout.
pub const PROBE_TIMEOUT_SECONDS: f32 = 1.0;

/// The most window owners the probe asks.
const MAX_OWNERS: usize = 128;

/// The window level of an ordinary app window (`kCGNormalWindowLevel`).
const NORMAL_LEVEL: i64 = 0;

/// The Mac's accessibility API on the Simulator's window, read as [the module](super) says: the
/// windows on screen of the device's title, asked through their owners, each element given the
/// client's deadline.
#[derive(Debug, Default)]
pub struct MacAccessibility {
    _private: (),
}

impl MacAccessibility {
    /// The Mac's accessibility API, asked for nothing until a read.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// An element the read holds for its own length, with the deadline its calls run under: the
/// client's, or `None` when it refused that one and kept its own.
#[derive(Debug, Clone)]
struct TimedElement {
    element: CFRetained<AXUIElement>,
    deadline: Option<Duration>,
}

impl TimedElement {
    /// `element`, given the client's deadline of its own.
    fn new(element: CFRetained<AXUIElement>) -> Self {
        let deadline =
            ax::set_messaging_timeout(&element, ax::MESSAGING_TIMEOUT_SECONDS).then(ax::timeout);
        Self { element, deadline }
    }
}

/// One read's calls of the API, as the screen search and the walk make them: it keeps the
/// deadline of the element its latest call was asked of, which a failure of that call names.
/// Calls run one at a time and a failure is answered before the next, so it is always the failed
/// call's.
#[derive(Debug, Default)]
struct ScreenRead {
    asking: Option<Duration>,
}

impl ScreenRead {
    /// `element`, about to be asked a call: its deadline is the one a failure names.
    fn ask<'a>(&mut self, element: &'a TimedElement) -> &'a AXUIElement {
        self.asking = element.deadline;
        &element.element
    }

    /// What a failed call answers: [`read_failure`] with the process's trust asked now and the
    /// deadline of the element the call was asked of.
    fn failed(&self, error: ProviderError) -> Error {
        read_failure(error, ax::trusted(), self.asking)
    }

    /// The child of `parent` at `index`, given the read's deadline.
    fn child(
        &mut self,
        parent: &TimedElement,
        index: usize,
    ) -> std::result::Result<Option<TimedElement>, ProviderError> {
        let Ok(index) = CFIndex::try_from(index) else {
            return Ok(None);
        };
        Ok(ax::child_at(self.ask(parent), index)?.map(TimedElement::new))
    }
}

impl HostAccessibility for MacAccessibility {
    fn read(&mut self, screen: &ScreenRequest) -> Result<HostScreen> {
        let (screen, _) = read_screen(screen)?;
        Ok(screen)
    }

    fn press(&mut self, screen: &ScreenRequest, wanted: &ScreenElement) -> Result<()> {
        let (read, walk) = read_screen(screen)?;
        let path = tree::locate(&read, wanted)?;
        let mut level = &walk.elements;
        let mut found = None;
        for index in &path {
            let Some(next) = level.get(*index) else {
                break;
            };
            found = Some(next);
            level = &next.children;
        }
        let found = found.ok_or_else(|| {
            Error::not_found("the element the read located is no longer in its place")
        })?;
        let label = wanted
            .description
            .clone()
            .or_else(|| wanted.title.clone())
            .unwrap_or_else(|| wanted.role.clone());
        let handle = &found.handle;
        pressed(
            ax::actions(&handle.element)
                .map(|names| names.iter().any(|action| action == "AXPress")),
            || ax::perform(&handle.element, "AXPress"),
            &label,
            handle.deadline,
            ax::trusted,
        )
    }
}

/// The screen `screen` names, read, and the walk with its elements' handles in the same shape.
fn read_screen(screen: &ScreenRequest) -> Result<(HostScreen, ScreenWalk<TimedElement>)> {
    if !ax::trusted() {
        return Err(untrusted());
    }
    let windows = titled_windows(&screen.title)?
        .into_iter()
        .map(TimedElement::new)
        .collect::<Vec<TimedElement>>();
    tree::read_screen(&mut ScreenRead::default(), screen, windows)
}

impl ScreenSource for ScreenRead {
    type Element = TimedElement;

    fn child_at(
        &mut self,
        parent: &TimedElement,
        index: usize,
    ) -> std::result::Result<Option<TimedElement>, ProviderError> {
        self.child(parent, index)
    }

    fn element(
        &mut self,
        element: &TimedElement,
    ) -> std::result::Result<ScreenElement, ProviderError> {
        let element = self.ask(element);
        let text = |name: &'static str| -> std::result::Result<Option<String>, ProviderError> {
            Ok(ax::attribute(element, name)?
                .as_deref()
                .and_then(ax::string))
        };
        let flag = |name: &'static str| -> std::result::Result<Option<bool>, ProviderError> {
            Ok(ax::attribute(element, name)?
                .as_deref()
                .and_then(ax::boolean))
        };
        let mut read = ScreenElement::new(text("AXRole")?.unwrap_or_default());
        read.subrole = text("AXSubrole")?;
        read.description = text("AXDescription")?;
        read.title = text("AXTitle")?;
        read.value = ax::attribute(element, "AXValue")?
            .as_deref()
            .and_then(|value| ax::string(value).or_else(|| ax::number_text(value)));
        read.help = text("AXHelp")?;
        read.identifier = text("AXIdentifier")?;
        read.enabled = flag("AXEnabled")?;
        read.focused = flag("AXFocused")?.unwrap_or(false);
        read.selected = flag("AXSelected")?;
        read.frame =
            ax::frame(element)?.map(|(x, y, width, height)| PointFrame::new(x, y, width, height));
        Ok(read)
    }
}

impl WindowTree for ScreenRead {
    type Element = TimedElement;

    fn child_at(
        &mut self,
        element: &TimedElement,
        index: usize,
    ) -> std::result::Result<Option<TimedElement>, ProviderError> {
        self.child(element, index)
    }

    fn failure(&mut self, error: ProviderError) -> Error {
        self.failed(error)
    }

    fn frame(
        &mut self,
        element: &TimedElement,
    ) -> std::result::Result<Option<PointFrame>, ProviderError> {
        Ok(ax::frame(self.ask(element))?
            .map(|(x, y, width, height)| PointFrame::new(x, y, width, height)))
    }

    fn facts(&mut self, element: &TimedElement) -> std::result::Result<WindowFacts, ProviderError> {
        let frame = self.frame(element)?;
        let element = self.ask(element);
        let text = |name: &'static str| -> std::result::Result<Option<String>, ProviderError> {
            Ok(ax::attribute(element, name)?
                .as_deref()
                .and_then(ax::string))
        };
        let role = text("AXRole")?;
        tree::window_facts(Ok(role), text("AXSubrole"), Ok(frame))
    }

    fn identity(&mut self, window: &TimedElement) -> Result<Vec<Option<String>>> {
        let window = self.ask(window);
        let mut texts = Vec::new();
        for name in ["AXIdentifier", "AXDocument"] {
            // One unit past the limit, so `window_identity` can tell a longer text.
            texts.push(
                ax::attribute(window, name)
                    .map_err(|error| self.failed(error))?
                    .as_deref()
                    .and_then(|value| ax::string_within(value, IDENTITY_TEXT_LIMIT + 1)),
            );
        }
        Ok(texts)
    }
}

/// The processes that own an ordinary window on screen, front to back, this one left out.
fn window_owners() -> Result<Vec<i32>> {
    let option =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let list =
        CGWindowListCopyWindowInfo(option, kCGNullWindowID).ok_or_else(|| Error::Platform {
            effect: None,
            message: "the window server listed no windows".to_owned(),
            retry: flui_protocol::error::Retry::Never,
        })?;
    // SAFETY: `CGWindowListCopyWindowInfo` returns an array of dictionaries keyed by strings
    // (CGWindow.h).
    let list =
        unsafe { CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFType>>>(list) };
    // SAFETY: the keys are constant strings Quartz exports.
    let (pid_key, layer_key) = unsafe { (kCGWindowOwnerPID, kCGWindowLayer) };
    let number = |dictionary: &CFDictionary<CFString, CFType>, key: &CFString| {
        dictionary
            .get(key)
            .and_then(|value| value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i64))
    };
    let own = i64::from(std::process::id());
    let mut owners: Vec<i32> = Vec::new();
    for window in &*list {
        let window: &CFDictionary<CFString, CFType> = &window;
        let (Some(pid), Some(layer)) = (number(window, pid_key), number(window, layer_key)) else {
            continue;
        };
        let Ok(pid) = i32::try_from(pid) else {
            continue;
        };
        if layer == NORMAL_LEVEL && i64::from(pid) != own && !owners.contains(&pid) {
            owners.push(pid);
            if owners.len() >= MAX_OWNERS {
                break;
            }
        }
    }
    Ok(owners)
}

/// The windows on screen titled `title`, asked within the probe's second. An owner that does not
/// answer, or fails, shows no device and the probe asks the next, unless the failure is the
/// permission taken back.
fn titled_windows(title: &str) -> Result<Vec<CFRetained<AXUIElement>>> {
    let mut found = Vec::new();
    for pid in window_owners()? {
        let app = ax::application(pid, PROBE_TIMEOUT_SECONDS);
        let windows = match ax::elements(&app, "AXWindows") {
            Ok(windows) => windows,
            Err(_) if !ax::trusted() => return Err(untrusted()),
            Err(_) => continue,
        };
        for window in windows {
            let named = match ax::attribute(&window, "AXTitle") {
                Ok(named) => named.as_deref().and_then(ax::string),
                Err(_) if !ax::trusted() => return Err(untrusted()),
                Err(_) => continue,
            };
            if named.as_deref() == Some(title) {
                found.push(window);
            }
        }
    }
    Ok(found)
}

/// Every window on screen titled `title`, recorded from the window element down, each attribute
/// the read asks (`ScreenSource::element`'s, and `AXDocument`) asked as the read asks it, within
/// `testing::RECORD_MAX_NODES` elements and `testing::RECORD_MAX_DEPTH` levels each. A call that
/// fails is recorded as the element's failure, and the recording goes on.
#[cfg(feature = "testing")]
pub(crate) fn record_windows(title: &str) -> Result<Vec<crate::testing::RecordedElement>> {
    if !ax::trusted() {
        return Err(untrusted());
    }
    let mut read = ScreenRead::default();
    let mut recorded = Vec::new();
    for window in titled_windows(title)? {
        let mut budget = crate::testing::RECORD_MAX_NODES;
        let window = TimedElement::new(window);
        recorded.push(record_element(&mut read, &window, 0, &mut budget)?);
    }
    Ok(recorded)
}

/// `element`, `depth` levels down, and its children within what is left of `budget`.
#[cfg(feature = "testing")]
fn record_element(
    read: &mut ScreenRead,
    element: &TimedElement,
    depth: usize,
    budget: &mut usize,
) -> Result<crate::testing::RecordedElement> {
    let mut failures: Vec<String> = Vec::new();
    let mut fail = |name: &str, error: ProviderError| {
        if !ax::trusted() {
            return Err(untrusted());
        }
        failures.push(format!("{name}: {error:?}"));
        Ok(())
    };
    let mut value = |name: &'static str| -> Result<Option<CFRetained<CFType>>> {
        match ax::attribute(read.ask(element), name) {
            Ok(value) => Ok(value),
            Err(error) => fail(name, error).map(|()| None),
        }
    };
    let text = |value: Option<CFRetained<CFType>>| value.as_deref().and_then(ax::string);
    let flag = |value: Option<CFRetained<CFType>>| value.as_deref().and_then(ax::boolean);
    let role = text(value("AXRole")?).unwrap_or_default();
    let subrole = text(value("AXSubrole")?);
    let description = text(value("AXDescription")?);
    let title = text(value("AXTitle")?);
    let shown = value("AXValue")?
        .as_deref()
        .and_then(|value| ax::string(value).or_else(|| ax::number_text(value)));
    let help = text(value("AXHelp")?);
    // As the window's identity reads them (`identity`): one unit past the limit, so a replay
    // tells a longer text; the walk's own cut is the replay's to make.
    let identity = |value: Option<CFRetained<CFType>>| {
        value
            .as_deref()
            .and_then(|value| ax::string_within(value, IDENTITY_TEXT_LIMIT + 1))
    };
    let identifier = identity(value("AXIdentifier")?);
    let document = identity(value("AXDocument")?);
    let enabled = flag(value("AXEnabled")?);
    let focused = flag(value("AXFocused")?).unwrap_or(false);
    let selected = flag(value("AXSelected")?);
    let frame = match ax::frame(read.ask(element)) {
        Ok(frame) => frame.map(|(x, y, width, height)| [x, y, width, height]),
        Err(error) => fail("AXPosition/AXSize", error).map(|()| None)?,
    };
    let mut recorded = crate::testing::RecordedElement {
        depth,
        role,
        subrole,
        title,
        description,
        value: shown,
        help,
        identifier,
        document,
        frame,
        enabled,
        focused,
        selected,
        child_count: 0,
        children_unread: false,
        failures: Vec::new(),
        children: Vec::new(),
    };
    recorded.failures = failures;
    loop {
        let index = recorded.child_count;
        let child = match read.child(element, index) {
            Ok(Some(child)) => child,
            Ok(None) => break,
            // Recorded with its kind, a list gone included, so a replay cuts it the same way.
            Err(error) => {
                if !ax::trusted() {
                    return Err(untrusted());
                }
                recorded
                    .failures
                    .push(format!("AXChildren[{index}]: {error:?}"));
                recorded.children_unread = true;
                break;
            }
        };
        recorded.child_count += 1;
        // The recorder's own bound: the list is cut where it stopped, with no failure recorded.
        if depth + 1 > crate::testing::RECORD_MAX_DEPTH || *budget == 0 {
            recorded.children_unread = true;
            break;
        }
        *budget -= 1;
        recorded
            .children
            .push(record_element(read, &child, depth + 1, budget)?);
    }
    Ok(recorded)
}

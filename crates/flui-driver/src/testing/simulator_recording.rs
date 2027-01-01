//! The Simulator's windows as a Mac's accessibility API served them, recorded: a
//! [`SimulatorRecording`] is plain data (`serde`), the form `tests/ios/` keeps, and
//! [`RecordedWindows`] serves one again as the windows the iOS Simulator lane's screen search and
//! walk read (`tree::find_screen`, `tree::read_screen`), on every host. On macOS,
//! `record_simulator_windows` takes a recording of the windows on screen through the lane's own
//! reader (`accessibility::MacAccessibility`'s calls), so what a recording holds is what the lane
//! reads.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use flui_foundation::{MonotonicClock, SystemClock};
use flui_protocol::error::ErrorCode;
use flui_protocol::session::Placement;
use flui_protocol::tree::{OUTLINE_TEXT_LIMIT, Tree};

use crate::Driver;
use crate::error::{AwaitedCondition, Error};
use crate::lane::ios_simulator::accessibility::{
    PointFrame, ScreenElement, ScreenSource, read_failure,
};
use crate::lane::ios_simulator::device::{self, Simulator, Udid};
use crate::lane::ios_simulator::tree::{self, WindowFacts, WindowTree};
use crate::lane::walk::ProviderError;

/// The most elements `record_simulator_windows` (macOS) reads of one window, the window among
/// them ([`record_tree`]): past DeviceHub's chrome and a scenario app's elements together.
pub const RECORD_MAX_NODES: usize = 20_000;

/// The deepest [`record_tree`] reads in a window, the window at 0: an element at depth `d` sits
/// about `2d + 4` JSON containers deep in a recording, and `serde_json` reads 128 at most, so a
/// recording of every depth to this one reads back.
pub const RECORD_MAX_DEPTH: usize = 60;

/// The windows a recording is taken from, as [`record_tree`] walks them: the Mac's accessibility
/// API through the lane's reader (`record_simulator_windows`, macOS), or a test's tree.
pub trait RecordSource {
    /// One element.
    type Element;

    /// `element`'s attributes, as the lane's reader asks them, its children and its depth left
    /// for [`record_tree`] to fill: a call that fails is kept among its `failures` as
    /// `attribute: kind`, and the recording goes on.
    ///
    /// # Errors
    ///
    /// The permission to read taken back, which ends the recording.
    fn read(&mut self, element: &Self::Element) -> crate::error::Result<RecordedElement>;

    /// The child of `parent` at `index`; `None` past the last.
    ///
    /// # Errors
    ///
    /// As the API answered, which the recording keeps as the list's failure.
    fn child_at(
        &mut self,
        parent: &Self::Element,
        index: usize,
    ) -> std::result::Result<Option<Self::Element>, ProviderError>;

    /// Asked when a child's listing failed: the refusal that ends the recording, when the
    /// permission to read was taken back.
    fn refusal(&mut self) -> Option<Error>;
}

/// `root` and its descendants as `source` serves them, `max_nodes` elements at most, the root
/// among them (always read), within [`RECORD_MAX_DEPTH`] levels. A child list that fails is cut
/// there, its failure kept as `AXChildren[index]: kind` so a replay cuts it the same way; one
/// the recorder's own bound cuts is marked unread with no failure.
///
/// # Errors
///
/// The refusal `source` answers when the permission to read was taken back.
pub fn record_tree<S: RecordSource>(
    source: &mut S,
    root: &S::Element,
    max_nodes: usize,
) -> crate::error::Result<RecordedElement> {
    // The root is charged too.
    let mut left = max_nodes.saturating_sub(1);
    record_node(source, root, 0, &mut left)
}

/// `element`, `depth` levels down, and its children within what is left of `left`.
fn record_node<S: RecordSource>(
    source: &mut S,
    element: &S::Element,
    depth: usize,
    left: &mut usize,
) -> crate::error::Result<RecordedElement> {
    let mut recorded = source.read(element)?;
    recorded.depth = depth;
    loop {
        let index = recorded.child_count;
        let child = match source.child_at(element, index) {
            Ok(Some(child)) => child,
            Ok(None) => break,
            Err(error) => {
                if let Some(refused) = source.refusal() {
                    return Err(refused);
                }
                recorded
                    .failures
                    .push(format!("AXChildren[{index}]: {error:?}"));
                recorded.children_unread = true;
                break;
            }
        };
        recorded.child_count += 1;
        if depth + 1 > RECORD_MAX_DEPTH || *left == 0 {
            recorded.children_unread = true;
            break;
        }
        *left -= 1;
        recorded
            .children
            .push(record_node(source, &child, depth + 1, left)?);
    }
    Ok(recorded)
}

/// The attributes the lane's walk reads of an element of the screen, as a recording names them.
const SCREEN_ATTRIBUTES: [&str; 11] = [
    "AXRole",
    "AXSubrole",
    "AXDescription",
    "AXTitle",
    "AXValue",
    "AXHelp",
    "AXIdentifier",
    "AXEnabled",
    "AXFocused",
    "AXSelected",
    "AXPosition/AXSize",
];

/// The windows of one device as a Mac's accessibility API served them while an app ran on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimulatorRecording {
    /// The app that hosts the device's window: `DeviceHub` (Xcode 27 on) or `Simulator`.
    pub host: String,
    /// `xcodebuild -version`, its lines joined by a space: `Xcode 27.1 Build version 27A9275`.
    pub xcode: String,
    /// The device, as `simctl list devices --json` lists it.
    pub device: RecordedDevice,
    /// What the device showed, for people: the app, the scenario and the pose.
    pub shows: String,
    /// The app's window as the app reported it, when the recorder reached its agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    /// The app's own tree of that window, read through its agent, when the recorder reached it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Tree>,
    /// Every window on screen titled for the device, from the window element down.
    pub windows: Vec<RecordedElement>,
}

/// A device as `simctl list devices --json` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RecordedDevice {
    /// `udid`.
    pub udid: String,
    /// `name`.
    pub name: String,
    /// The runtime it is listed under: `com.apple.CoreSimulator.SimRuntime.iOS-27-1`.
    pub runtime: String,
    /// `deviceTypeIdentifier`.
    pub device_type: String,
    /// `state`.
    pub state: String,
}

impl RecordedDevice {
    /// The device `udid` is, named `name`, of `device_type`, in `state`, under `runtime`.
    #[must_use]
    pub fn new(
        udid: impl Into<String>,
        name: impl Into<String>,
        runtime: impl Into<String>,
        device_type: impl Into<String>,
        state: impl Into<String>,
    ) -> Self {
        Self {
            udid: udid.into(),
            name: name.into(),
            runtime: runtime.into(),
            device_type: device_type.into(),
            state: state.into(),
        }
    }

    /// The device as the lane reads it from `simctl list devices --json`: the recorded fields
    /// listed as `simctl` lists them and read back by the lane's own parser, so its window's
    /// title is `accessibility::window_title`'s.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when the recorded fields name no device the parser reads.
    pub fn simulator(&self) -> crate::error::Result<Simulator> {
        let listing = serde_json::json!({
            "devices": {
                self.runtime.as_str(): [{
                    "udid": self.udid,
                    "name": self.name,
                    "state": self.state,
                    "isAvailable": true,
                    "deviceTypeIdentifier": self.device_type,
                }]
            }
        });
        let simulators = device::parse_devices(listing.to_string().as_bytes())
            .map_err(Error::invalid_argument)?;
        let udid = Udid::try_new(self.udid.as_str())?;
        device::choose(&simulators, &udid).cloned()
    }
}

/// Wait until `driver`'s app shows a window that has committed its semantics tree, within
/// `within`: an app on a simulator binds its endpoint before its scene connects, so a session
/// attached at once finds no window yet, then a window whose read answers busy. What the
/// real-Simulator runs and the recorder wait for before they read. The OS clock times it
/// ([`wait_for_committed_window_on`]).
///
/// # Errors
///
/// [`Error::Timeout`] when no committed window shows within `within`; any failure of a read
/// other than busy, as the driver answered it.
pub fn wait_for_committed_window(
    driver: &mut Driver,
    within: Duration,
) -> crate::error::Result<()> {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0634: a Simulator commits its window some time after the launch and tells nobody"
    )]
    let pause = std::thread::sleep;
    wait_for_committed_window_on(driver, within, &SystemClock, pause)
}

/// [`wait_for_committed_window`] timed by `clock`, pausing between tries with `pause`, so a test
/// runs it on a virtual timeline (`ManualClock`, which `pause` advances) with no wall-clock
/// sleep: it asks the app only while its deadline on `clock` is ahead, and each pause is the
/// poll or the time left, whichever is shorter.
///
/// # Errors
///
/// As [`wait_for_committed_window`].
pub fn wait_for_committed_window_on(
    driver: &mut Driver,
    within: Duration,
    clock: &dyn MonotonicClock,
    mut pause: impl FnMut(Duration),
) -> crate::error::Result<()> {
    let deadline = clock.now() + within;
    loop {
        if !driver.windows()?.is_empty() {
            match driver.main_window()?.read() {
                Ok(_) => return Ok(()),
                Err(Error::Busy { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        // The pause ends at the deadline at the latest, and nothing is asked once it has passed.
        let left = deadline.saturating_duration_since(clock.now());
        pause(left.min(COMMIT_POLL));
        if clock.now() >= deadline {
            return Err(Error::Timeout {
                awaited: AwaitedCondition::Agent,
                effect: None,
                message: format!(
                    "the app showed no window with a committed semantics tree within {within:?}"
                ),
                retry: ErrorCode::Timeout.default_retry(),
            });
        }
    }
}

/// How often [`wait_for_committed_window`] asks the app again.
const COMMIT_POLL: Duration = Duration::from_millis(100);

/// One element of a window as the API served it: the attributes the lane reads
/// ([`ScreenElement`]'s) and `AXDocument`, its place in the window, and its children.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RecordedElement {
    /// How deep it sits: 0 for the window.
    pub depth: usize,
    /// `AXRole`.
    pub role: String,
    /// `AXSubrole`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subrole: Option<String>,
    /// `AXTitle`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `AXDescription`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `AXValue`, as text: a number as its digits, a flag as `1` or `0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// `AXHelp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// `AXIdentifier`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// `AXDocument`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    /// `AXPosition` and `AXSize` in the Mac's global points, `[x, y, width, height]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<[f64; 4]>,
    /// `AXEnabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// `AXFocused`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub focused: bool,
    /// `AXSelected`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    /// How many children the API listed.
    pub child_count: usize,
    /// Whether the recorder stopped short of its children ([`RECORD_MAX_NODES`],
    /// [`RECORD_MAX_DEPTH`], or the element gone while they were listed).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub children_unread: bool,
    /// The calls of the API that failed on it, each `attribute: error`: an attribute it failed to
    /// answer is recorded as absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
    /// Its children, in the API's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<RecordedElement>,
}

impl RecordedElement {
    /// The element as the lane's walk reads it, its children left out.
    #[must_use]
    pub fn screen_element(&self) -> ScreenElement {
        let mut element = ScreenElement::new(self.role.clone());
        element.subrole.clone_from(&self.subrole);
        element.description.clone_from(&self.description);
        element.title.clone_from(&self.title);
        element.value.clone_from(&self.value);
        element.help.clone_from(&self.help);
        // The walk reads an identifier cut at the outline's limit; the recording keeps it as the
        // window's identity reads it, longer.
        element.identifier = self.identifier.as_ref().map(|identifier| {
            identifier
                .chars()
                .take(OUTLINE_TEXT_LIMIT)
                .collect::<String>()
        });
        element.enabled = self.enabled;
        element.focused = self.focused;
        element.selected = self.selected;
        element.frame = self.point_frame();
        element
    }

    /// Its frame as the lane reads one.
    #[must_use]
    pub fn point_frame(&self) -> Option<PointFrame> {
        self.frame
            .map(|[x, y, width, height]| PointFrame::new(x, y, width, height))
    }

    /// The failure the API answered when `attribute` of it was read (`AXSubrole`, or
    /// `AXChildren[3]` for the list's fourth child), as the recording keeps it: the kind the
    /// reader met, `Timeout`, `Gone` or `Failed(…)`, read back as that kind.
    ///
    /// # Errors
    ///
    /// The recorded [`ProviderError`], when one is recorded.
    pub fn failed(&self, attribute: &str) -> std::result::Result<(), ProviderError> {
        let Some(kind) = self.failures.iter().find_map(|failure| {
            failure
                .strip_prefix(attribute)
                .and_then(|rest| rest.strip_prefix(": "))
        }) else {
            return Ok(());
        };
        Err(match kind {
            "Timeout" => ProviderError::Timeout,
            "Gone" => ProviderError::Gone,
            other => ProviderError::Failed(
                other
                    .strip_prefix("Failed(")
                    .and_then(|why| why.strip_suffix(')'))
                    .map_or(other, |why| why.trim_matches('"'))
                    .to_owned(),
            ),
        })
    }

    /// What a read of its child at `index` answers, as the recording keeps its list: the child
    /// recorded there; past the last one, the end of the list, unless the recorder stopped short
    /// of it, when the failure it met there answers, or, where it met none (its own bound),
    /// [`ProviderError::Gone`], a list cut short, since the recording cannot say what followed.
    ///
    /// # Errors
    ///
    /// As above, past the children the recording holds.
    pub fn child_at(
        &self,
        index: usize,
    ) -> std::result::Result<Option<&RecordedElement>, ProviderError> {
        if let Some(child) = self.children.get(index) {
            return Ok(Some(child));
        }
        if !self.children_unread {
            return Ok(None);
        }
        self.failed(&format!("AXChildren[{}]", self.children.len()))?;
        Err(ProviderError::Gone)
    }

    /// The elements under it, itself first, depth first in the API's order.
    pub fn descendants(&self) -> impl Iterator<Item = &RecordedElement> + '_ {
        let mut stack = vec![self];
        std::iter::from_fn(move || {
            let next = stack.pop()?;
            stack.extend(next.children.iter().rev());
            Some(next)
        })
    }
}

/// A [`SimulatorRecording`]'s windows served again as the Mac's API served them: the screen
/// search's [`WindowTree`] and the walk's [`ScreenSource`], an element named by its index in
/// the recording, depth first. Each call answers as the Mac's reader met it, asked in the order
/// that reader asks: an attribute recorded as failed fails again with the kind recorded
/// ([`RecordedElement::failed`]), a child list the recorder stopped short of ends where it
/// stopped ([`RecordedElement::child_at`]), and the window's identity texts are recorded as far
/// as the identity reads them. Two limits stay: a list the recorder's own bound cut replays as
/// cut by an element gone, since the recording cannot say what followed; and a recording is one
/// read, so a failure a read again would not meet replays every time.
#[derive(Debug)]
pub struct RecordedWindows<'a> {
    elements: Vec<&'a RecordedElement>,
    children: Vec<Vec<usize>>,
    windows: Vec<usize>,
}

impl<'a> RecordedWindows<'a> {
    /// The windows `recording` holds.
    #[must_use]
    pub fn new(recording: &'a SimulatorRecording) -> Self {
        let mut served = Self {
            elements: Vec::new(),
            children: Vec::new(),
            windows: Vec::new(),
        };
        for window in &recording.windows {
            let index = served.add(window);
            served.windows.push(index);
        }
        served
    }

    fn add(&mut self, element: &'a RecordedElement) -> usize {
        let index = self.elements.len();
        self.elements.push(element);
        self.children.push(Vec::new());
        for child in &element.children {
            let child = self.add(child);
            self.children[index].push(child);
        }
        index
    }

    /// The windows, in the recording's order: what `tree::find_screen` is handed.
    #[must_use]
    pub fn windows(&self) -> Vec<usize> {
        self.windows.clone()
    }

    /// The element `index` names.
    ///
    /// # Panics
    ///
    /// For an index no element of the recording has.
    #[must_use]
    pub fn element(&self, index: usize) -> &'a RecordedElement {
        self.elements[index]
    }

    /// The child of `parent` at `index` as [`RecordedElement::child_at`] answers it, by its index
    /// in the recording.
    fn child(
        &self,
        parent: usize,
        index: usize,
    ) -> std::result::Result<Option<usize>, ProviderError> {
        Ok(self.elements[parent]
            .child_at(index)?
            .and(self.children[parent].get(index).copied()))
    }
}

impl WindowTree for RecordedWindows<'_> {
    type Element = usize;

    fn child_at(
        &mut self,
        element: &usize,
        index: usize,
    ) -> std::result::Result<Option<usize>, ProviderError> {
        self.child(*element, index)
    }

    fn failure(&mut self, error: ProviderError) -> Error {
        read_failure(error, true, None)
    }

    fn frame(&mut self, element: &usize) -> std::result::Result<Option<PointFrame>, ProviderError> {
        let element = self.elements[*element];
        element.failed("AXPosition/AXSize")?;
        Ok(element.point_frame())
    }

    /// In the order the Mac's reader asks: the frame, the role, then the subrole.
    fn facts(&mut self, element: &usize) -> std::result::Result<WindowFacts, ProviderError> {
        let frame = self.frame(element)?;
        let element = self.elements[*element];
        element.failed("AXRole")?;
        tree::window_facts(
            Ok(Some(element.role.clone())),
            element
                .failed("AXSubrole")
                .map(|()| element.subrole.clone()),
            Ok(frame),
        )
    }

    fn identity(&mut self, window: &usize) -> crate::error::Result<Vec<Option<String>>> {
        let window = self.elements[*window];
        for name in ["AXIdentifier", "AXDocument"] {
            window
                .failed(name)
                .map_err(|error| read_failure(error, true, None))?;
        }
        Ok(vec![window.identifier.clone(), window.document.clone()])
    }
}

impl ScreenSource for RecordedWindows<'_> {
    type Element = usize;

    fn child_at(
        &mut self,
        parent: &usize,
        index: usize,
    ) -> std::result::Result<Option<usize>, ProviderError> {
        self.child(*parent, index)
    }

    fn element(&mut self, element: &usize) -> std::result::Result<ScreenElement, ProviderError> {
        let element = self.elements[*element];
        for name in SCREEN_ATTRIBUTES {
            element.failed(name)?;
        }
        Ok(element.screen_element())
    }
}

/// Every window on screen titled `title`, recorded from the window element down within
/// [`RECORD_MAX_NODES`] elements and [`RECORD_MAX_DEPTH`] levels each, through the calls the
/// lane's Mac reader makes.
///
/// # Errors
///
/// `NotSupported` naming `macos_permission_accessibility` when the process is no trusted
/// accessibility client; the API's failure otherwise.
#[cfg(target_os = "macos")]
pub fn record_simulator_windows(title: &str) -> crate::error::Result<Vec<RecordedElement>> {
    crate::lane::ios_simulator::accessibility::record_windows(title)
}

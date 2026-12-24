//! The iOS Simulator lane's read against the accessibility trees a Mac served for the Simulator's
//! window, recorded (`tests/ios/`, written by `examples/ios_simulator_record.rs` through the
//! lane's own Mac reader): the window chosen by what it names, the screen found where the host
//! puts it, the elements matched to the app's own tree read at the same moment, and every role of
//! the role table as the bridge served it.
//!
//! Recorded on DeviceHub (Xcode 27.1, 27A9275) with an iPhone Duo simulator on iOS 27.1, closed,
//! so its outer screen lit: the scenario apps of `tests/apps.rs` (`controls`, `roles`) upright and
//! turned a quarter, `controls` once with its comment field tapped and the soft keyboard up, and
//! `controls` once with the device open, the app on its inner screen. The screen's groups and the
//! app's elements are framed outside DeviceHub's window, at the app's own points: the lane places
//! an element only from its screen's frame. Simulator.app is not recorded here.
//!
//! The recorded apps spoke protocol 0.60. Their trees are restated here as protocol 0.66 writes them,
//! one list of nodes with the depth of each and `e5` for `e4294967300`; everything else is as it was
//! served.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_driver::lane::ios_simulator::accessibility::{
    self, HostScreen, PointFrame, ScreenElement, ScreenRequest, ScreenSource, WindowIdentity,
};
use flui_driver::lane::ios_simulator::roles::{self, ROLES, SCREEN_SUBROLE};
use flui_driver::lane::ios_simulator::tree::{self, Placing, WindowTree};
use flui_driver::lane::walk::ProviderError;
use flui_driver::projection::{Projection, ProjectionDifference};
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::method::{self, Method as _};
use flui_driver::protocol::tree::{OUTLINE_TEXT_LIMIT, Preorder, Rect, Tree};
use flui_driver::testing::{
    RECORD_MAX_DEPTH, RecordSource, RecordedDevice, RecordedElement, RecordedWindows, Reply,
    ScriptedAgent, SimulatorRecording, record_tree, wait_for_committed_window,
    wait_for_committed_window_on,
};
use flui_driver::{Driver, Error};
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{ManualClock, MonotonicClock as _};
use serde_json::json;

/// A recording, by its file under `tests/ios/`.
struct Recorded {
    name: &'static str,
    json: &'static str,
}

const ROLES_UPRIGHT: Recorded = Recorded {
    name: "devicehub_roles",
    json: include_str!("ios/devicehub_roles.json"),
};
const ROLES_TURNED: Recorded = Recorded {
    name: "devicehub_roles_turned",
    json: include_str!("ios/devicehub_roles_turned.json"),
};
const CONTROLS_UPRIGHT: Recorded = Recorded {
    name: "devicehub_controls",
    json: include_str!("ios/devicehub_controls.json"),
};
const CONTROLS_TURNED: Recorded = Recorded {
    name: "devicehub_controls_turned",
    json: include_str!("ios/devicehub_controls_turned.json"),
};
const CONTROLS_KEYBOARD: Recorded = Recorded {
    name: "devicehub_controls_keyboard",
    json: include_str!("ios/devicehub_controls_keyboard.json"),
};
const CONTROLS_OPEN: Recorded = Recorded {
    name: "devicehub_open_controls",
    json: include_str!("ios/devicehub_open_controls.json"),
};

/// The recordings of a device whose lit screen shows the app.
const SHOWN: [Recorded; 5] = [
    ROLES_UPRIGHT,
    ROLES_TURNED,
    CONTROLS_UPRIGHT,
    CONTROLS_TURNED,
    CONTROLS_KEYBOARD,
];

fn read(recorded: &Recorded) -> SimulatorRecording {
    serde_json::from_str(recorded.json)
        .unwrap_or_else(|error| panic!("{} is a recording: {error}", recorded.name))
}

/// The screen the lane would ask for while the recorded app ran: the device's window by the
/// title the lane gives it, the app's window as the app reported it.
fn request(recording: &SimulatorRecording) -> ScreenRequest {
    let placement = recording
        .placement
        .as_ref()
        .expect("the recorder reached the app's agent");
    let simulator = recording
        .device
        .simulator()
        .expect("the recorded device reads as simctl lists one");
    ScreenRequest::new(
        accessibility::window_title(&simulator),
        simulator.udid,
        0,
        placement.size,
        placement.scale,
    )
}

fn app(recording: &SimulatorRecording) -> &Tree {
    recording
        .app
        .as_ref()
        .expect("the recorder read the app's tree")
}

/// The screen of `recording` as the lane reads it, and where it places it.
fn screen_of(recording: &SimulatorRecording) -> flui_driver::Result<(HostScreen, Placing)> {
    let request = request(recording);
    let mut windows = RecordedWindows::new(recording);
    let handed = windows.windows();
    let (screen, _) = tree::read_screen(&mut windows, &request, handed)?;
    let placing = Placing {
        screen: screen.frame,
        size: request.size,
        scale: request.scale,
    };
    Ok((screen, placing))
}

/// Every element of `recording`'s windows.
fn elements(recording: &SimulatorRecording) -> Vec<&RecordedElement> {
    recording
        .windows
        .iter()
        .flat_map(RecordedElement::descendants)
        .collect()
}

/// Each recording holds one window, titled as the lane titles the device's, naming no UUID of
/// its own (`AXIdentifier` is DeviceHub's window name, `AXDocument` is absent), so it is taken
/// while no other listed simulator shares its title.
#[test]
fn each_recorded_window_is_titled_for_its_device_and_names_no_uuid() {
    for recorded in SHOWN.iter().chain([&CONTROLS_OPEN]) {
        let recording = read(recorded);
        let request = request(&recording);
        assert_eq!(recording.host, "DeviceHub", "{}", recorded.name);
        assert_eq!(recording.windows.len(), 1, "{}", recorded.name);
        let window = &recording.windows[0];
        assert_eq!(
            (window.role.as_str(), window.title.as_deref()),
            ("AXWindow", Some(request.title.as_str())),
            "{}",
            recorded.name
        );
        assert_eq!(window.document, None, "{}", recorded.name);
        let identity =
            accessibility::window_identity(&request.udid, &[window.identifier.clone(), None]);
        assert_eq!(identity, WindowIdentity::Unknown, "{}", recorded.name);
        assert_eq!(
            tree::choose_window(&request, &[identity]).expect("the window is taken"),
            0
        );
    }
}

/// Where DeviceHub puts the screen: two hosting views each hold a plain group wrapping an
/// `iOSContentGroup` and, beside the wrapper, a second `iOSContentGroup` of the same children.
/// The lit screen's view frames its wrapper and the marked group beside it with the lit screen's
/// frame, and the marked group inside the wrapper with the other screen's; the other view frames
/// all three with the other screen's. No `iOSContentGroup` sits among the app's elements, and the
/// app's elements carry their `AXIdentifier`.
#[test]
fn the_recorded_windows_show_where_devicehub_puts_the_screen() {
    for recorded in &SHOWN {
        let recording = read(recorded);
        let marked: Vec<&RecordedElement> = elements(&recording)
            .into_iter()
            .filter(|element| element.subrole.as_deref() == Some(SCREEN_SUBROLE))
            .collect();
        assert_eq!(marked.len(), 4, "{}", recorded.name);
        for group in &marked {
            assert!(
                matches!(group.depth, 7 | 8),
                "{}: an iOSContentGroup at depth {}",
                recorded.name,
                group.depth
            );
            let below = group
                .children
                .iter()
                .flat_map(RecordedElement::descendants)
                .filter(|element| element.subrole.as_deref() == Some(SCREEN_SUBROLE))
                .count();
            assert_eq!(below, 0, "{}: a marked group inside the app", recorded.name);
        }
        let wrapped = elements(&recording)
            .into_iter()
            .filter(|element| {
                element.role == "AXGroup"
                    && element.subrole.is_none()
                    && element.children.len() == 1
                    && element.children[0].subrole.as_deref() == Some(SCREEN_SUBROLE)
            })
            .count();
        assert_eq!(
            wrapped, 2,
            "{}: plain wrappers of a marked group",
            recorded.name
        );
        let app = app(&recording);
        let identified = elements(&recording)
            .into_iter()
            .filter(|element| {
                element
                    .identifier
                    .as_deref()
                    .is_some_and(|identifier| tree::element_of(&app.nodes, identifier).is_some())
            })
            .count();
        assert!(
            identified > 0,
            "{}: no app identifier reached",
            recorded.name
        );
    }
}

/// The search finds the screen in every recorded window, upright and turned, with the soft
/// keyboard up: the `iOSContentGroup` with the lit screen's frame, whose shape is the app's window
/// upright and the app's window turned back when the device is turned, since the bridge keeps the
/// screen's frame upright and lays the app's elements out from its corner as the app does.
#[test]
fn the_screen_is_found_in_every_recorded_window() {
    for recorded in &SHOWN {
        let recording = read(recorded);
        let request = request(&recording);
        let mut windows = RecordedWindows::new(&recording);
        let handed = windows.windows();
        let (found, frame) = tree::find_screen(&mut windows, &request, handed)
            .unwrap_or_else(|error| panic!("{}: {error:?}", recorded.name));
        let found = windows.element(found);
        assert_eq!(
            found.subrole.as_deref(),
            Some(SCREEN_SUBROLE),
            "{}",
            recorded.name
        );
        let (width, height) = (request.size.width, request.size.height);
        let upright = (width.min(height), width.max(height));
        assert_eq!(
            (frame.width, frame.height),
            upright,
            "{}: the screen's frame is upright",
            recorded.name
        );
    }
}

/// With the device open, the app on the inner screen, the search takes the inner screen's group,
/// upright, of the app's turned window drawn smaller; but the bridge frames the app's elements as
/// on the closed device, at the app's own points from the outer screen's corner, so no frame
/// agrees with the group it sits in. The read answers the screen with every element placed off
/// its node: none matches, a press by the app's identifier finds no element, and the projection
/// differs where a matched node would carry the app's own value. What the lane needs to place
/// them is owed (`docs/gaps.md`): this pins the recorded frames and the outcome they give.
#[test]
fn an_open_devices_elements_are_framed_from_the_outer_screens_corner() {
    let recording = read(&CONTROLS_OPEN);
    let (screen, placing) = screen_of(&recording).expect("the inner screen's group is found");
    let size = request(&recording).size;
    assert_eq!(
        (screen.frame.width, screen.frame.height),
        (626.0, 890.0),
        "the inner screen's group, upright"
    );
    assert!(tree::screen_scale(screen.frame, size).is_some_and(|scale| scale < 0.95));
    // The closed device's screen, whose corner the elements are framed from.
    let outer = PointFrame::new(1020.0, 1058.0, 466.0, 678.0);
    let closed = read(&CONTROLS_UPRIGHT);
    assert!(
        elements(&closed)
            .into_iter()
            .any(|element| element.subrole.as_deref() == Some(SCREEN_SUBROLE)
                && element.point_frame() == Some(outer))
    );
    let app = app(&recording);
    let node = tree::element_of(&app.nodes, "comment").expect("the app's comment field");
    let surface = node.surface_rect.expect("placed on the surface");
    let comment = screen
        .elements
        .iter()
        .find(|element| element.identifier.as_deref() == Some("comment"))
        .and_then(|element| element.frame)
        .expect("the comment field is served with a frame");
    let points = |pixels: i32| f64::from(pixels) / placing.scale;
    let near = |a: f64, b: f64| (a - b).abs() <= tree::BOUNDS_TOLERANCE_POINTS;
    assert!(
        near(comment.x, outer.x + points(surface.x))
            && near(comment.y, outer.y + points(surface.y))
            && near(comment.width, size.width),
        "{comment:?} is not the app's {surface:?} from {outer:?}"
    );
    // The outcome: the read answers, and no element lands on its node.
    for identifier in ["like", "likes", "subscribe", "comment", "pad"] {
        assert_eq!(
            tree::matched_element(&screen, app, placing, identifier).expect("the read answers"),
            None,
            "{identifier}"
        );
    }
    let projected = tree::read(&screen, app, placing).expect("the read answers");
    assert!(!Projection::of(app, &projected).is_equal());
}

/// Each recorded screen projects to the app's own tree read at the same moment: every element
/// matched to its node by role, label, state, identifier and bounds, upright and turned.
#[test]
fn each_recorded_screen_projects_to_the_apps_tree() {
    for recorded in [
        ROLES_UPRIGHT,
        ROLES_TURNED,
        CONTROLS_UPRIGHT,
        CONTROLS_TURNED,
    ] {
        let recording = read(&recorded);
        let (screen, placing) =
            screen_of(&recording).unwrap_or_else(|error| panic!("{}: {error:?}", recorded.name));
        let app = app(&recording);
        let projected = tree::read(&screen, app, placing)
            .unwrap_or_else(|error| panic!("{}: {error:?}", recorded.name));
        let projection = Projection::of(app, &projected);
        assert!(
            projection.is_equal(),
            "{}: {:#?}",
            recorded.name,
            projection.differences()
        );
        // The outline leaves rectangles out: the root is the app's window in its own pixels,
        // turned with the app where DeviceHub keeps the screen's group upright.
        let device = |points: f64| (points * placing.scale).round() as u32;
        let root = projected.nodes.first().expect("the screen");
        assert_eq!(
            root.rect,
            Some(Rect {
                x: 0,
                y: 0,
                width: device(placing.size.width),
                height: device(placing.size.height),
            }),
            "{}",
            recorded.name
        );
    }
}

/// With the soft keyboard up, its keys are elements of the screen after the app's announcers:
/// the app's elements still match, the announcers, which no longer end the list, are left out
/// of the projection by the identifier the bridge serves for them, and the keys stand as what the
/// OS shows beyond the app, never as an app node missing.
#[test]
fn the_soft_keyboards_keys_are_the_screens_elements_after_the_apps() {
    let recording = read(&CONTROLS_KEYBOARD);
    let (screen, placing) = screen_of(&recording).expect("the screen is read");
    let app = app(&recording);
    let projected = tree::read(&screen, app, placing).expect("the screen matches");
    for identifier in ["like", "subscribe", "comment", "pad"] {
        let node = tree::element_of(&projected.nodes, identifier)
            .unwrap_or_else(|| panic!("{identifier} matched"));
        assert_eq!(node.automation_id.as_deref(), Some(identifier));
    }
    let root = projected.nodes.first().expect("the screen");
    let keys = root
        .children()
        .filter(|node| node.identifier.is_none() && node.native_role == "AXButton")
        .count();
    assert!(keys >= 26, "the keyboard's keys stand unmatched: {keys}");
    let projection = Projection::of(app, &projected);
    assert!(
        !projection.os.contains("flui:announcer"),
        "{}",
        projection.os
    );
    let differences = projection.differences();
    assert!(
        !differences.is_empty()
            && differences
                .iter()
                .all(|difference| matches!(difference, ProjectionDifference::OnlyInOs(_))),
        "{differences:#?}"
    );
}

/// Every row of the role table reads as the role the bridge served for it, upright and turned:
/// each recorded element of the roles page, found by the `AXIdentifier` the app gave its node,
/// has the native role [`roles::native_for`] gives the row's AccessKit role.
#[test]
fn each_role_reads_as_the_bridge_served_it() {
    for recorded in [ROLES_UPRIGHT, ROLES_TURNED] {
        let recording = read(&recorded);
        let (screen, _) =
            screen_of(&recording).unwrap_or_else(|error| panic!("{}: {error:?}", recorded.name));
        let mut wrong = Vec::new();
        for row in ROLES {
            let identifier = format!("role.{}", row.role.name());
            let element = screen
                .elements
                .iter()
                .find(|element| element.identifier.as_deref() == Some(identifier.as_str()))
                .unwrap_or_else(|| panic!("{}: {identifier} was served", recorded.name));
            let served = roles::native_role(&element.role, element.subrole.as_deref());
            if served != row.native() {
                wrong.push(format!(
                    "{identifier}: table {}, served {served}",
                    row.native()
                ));
            }
        }
        assert!(wrong.is_empty(), "{}: {wrong:#?}", recorded.name);
    }
}

/// The roles page the scripted Simulator window serves (`ios_simulator_tree::roles_page`, which
/// the `ios-roles` scenario reads on every host) is the one DeviceHub served: each row's role,
/// subrole, label, hint and identifier, in order, the announcers after them.
#[test]
fn the_written_out_roles_page_is_the_recorded_one() {
    let facts = |element: &ScreenElement| {
        (
            element.role.clone(),
            element.subrole.clone(),
            element.description.clone(),
            element.help.clone(),
            element.identifier.clone(),
        )
    };
    let recording = read(&ROLES_UPRIGHT);
    let (screen, _) = screen_of(&recording).expect("the screen is read");
    let served: Vec<_> = screen
        .elements
        .iter()
        .filter(|element| {
            element
                .identifier
                .as_deref()
                .is_some_and(|id| id.starts_with("role."))
        })
        .map(facts)
        .collect();
    let written: Vec<_> = crate::ios_simulator_tree::roles_page()
        .elements
        .iter()
        .filter(|element| element.identifier.is_some())
        .map(facts)
        .collect();
    assert_eq!(written, served);
    assert_eq!(served.len(), ROLES.len());
}

/// The lit screen's marked group of a closed device's recording: the `iOSContentGroup` beside the
/// wrapper, framed with the app's window.
fn is_lit_screen(element: &RecordedElement) -> bool {
    element.subrole.as_deref() == Some(SCREEN_SUBROLE)
        && element.depth == 7
        && element.frame == Some([1020.0, 1058.0, 466.0, 678.0])
}

/// The first element of `element`'s tree that is `wanted`, to edit a recording.
fn find_mut<'a>(
    element: &'a mut RecordedElement,
    wanted: &dyn Fn(&RecordedElement) -> bool,
) -> Option<&'a mut RecordedElement> {
    if wanted(element) {
        return Some(element);
    }
    element
        .children
        .iter_mut()
        .find_map(|child| find_mut(child, wanted))
}

/// `recording`'s first element that is `wanted`.
fn edit<'a>(
    recording: &'a mut SimulatorRecording,
    wanted: &dyn Fn(&RecordedElement) -> bool,
) -> &'a mut RecordedElement {
    recording
        .windows
        .iter_mut()
        .find_map(|window| find_mut(window, wanted))
        .expect("the recording holds the element")
}

/// A subrole the screen's own group fails to answer fails the screen search itself, of whatever
/// kind: the group could be the marked screen, and read as plain the search would take the
/// hosting view around it, a group of nearly its shape, for the screen.
#[test]
fn a_subrole_the_screens_group_fails_to_answer_fails_the_search() {
    for (failure, timed_out) in [
        (
            "AXSubrole: Failed(\"the accessibility API answered -25200\")",
            false,
        ),
        ("AXSubrole: Timeout", true),
    ] {
        let mut recording = read(&CONTROLS_UPRIGHT);
        edit(&mut recording, &is_lit_screen)
            .failures
            .push(failure.to_owned());
        let request = request(&recording);
        let mut windows = RecordedWindows::new(&recording);
        let handed = windows.windows();
        let failed = tree::find_screen(&mut windows, &request, handed)
            .map(|(found, frame)| (windows.element(found).subrole.clone(), frame))
            .expect_err("the search fails");
        assert!(
            if timed_out {
                matches!(failed, Error::Timeout { .. })
            } else {
                matches!(failed, Error::Platform { .. })
            },
            "{failure}: {failed:?}"
        );
    }
}

/// A recording replays each failure as the kind the reader met: a toolbar button's subrole that
/// did not answer fails the read, where one that failed reads as none.
#[test]
fn a_recorded_failure_replays_as_the_kind_the_reader_met() {
    let hide_sidebar =
        |element: &RecordedElement| element.description.as_deref() == Some("Hide Sidebar");
    let mut recording = read(&CONTROLS_UPRIGHT);
    let button = edit(&mut recording, &hide_sidebar);
    assert_eq!(
        button.failures,
        ["AXSubrole: Failed(\"the accessibility API answered -25200\")"]
    );
    assert_eq!(
        button.failed("AXSubrole"),
        Err(ProviderError::Failed(
            "the accessibility API answered -25200".to_owned()
        ))
    );
    assert!(
        screen_of(&recording).is_ok(),
        "a failed subrole reads as none"
    );
    edit(&mut recording, &hide_sidebar).failures = vec!["AXSubrole: Timeout".to_owned()];
    let failed = screen_of(&recording).expect_err("a subrole that did not answer fails");
    assert!(matches!(failed, Error::Timeout { .. }), "{failed:?}");
    let button = edit(&mut recording, &hide_sidebar);
    button.failures = vec!["AXSubrole: Gone".to_owned()];
    assert_eq!(button.failed("AXSubrole"), Err(ProviderError::Gone));
}

/// A child list the recorder stopped short of ends where it stopped, with the failure it met
/// there, or as gone where it met none (its own bound); a list read whole ends at its last
/// child. A search over a chrome cut so refuses a plain group, as the live search does.
#[test]
fn a_list_the_recorder_stopped_short_of_replays_cut() {
    let mut list = RecordedElement::default();
    list.children = vec![RecordedElement::default()];
    assert!(list.child_at(0).expect("the child").is_some());
    assert_eq!(list.child_at(1), Ok(None), "a list read whole");
    list.children_unread = true;
    assert_eq!(
        list.child_at(1),
        Err(ProviderError::Gone),
        "the recorder's bound"
    );
    list.failures = vec!["AXChildren[1]: Timeout".to_owned()];
    assert_eq!(list.child_at(1), Err(ProviderError::Timeout));
    list.failures = vec!["AXChildren[1]: Gone".to_owned()];
    assert_eq!(list.child_at(1), Err(ProviderError::Gone));

    // The device's pane, its list cut by an element gone before the two screens' views: the
    // search finds no screen in the part it read, and says the chrome was cut there.
    let mut recording = read(&CONTROLS_UPRIGHT);
    let pane = edit(&mut recording, &|element: &RecordedElement| {
        element.depth == 5
            && element
                .children
                .iter()
                .any(|child| child.frame == Some(LIT_VIEW))
    });
    let at = pane
        .children
        .iter()
        .position(|child| child.frame == Some(LIT_VIEW))
        .expect("the lit screen's view");
    pane.children.truncate(at);
    pane.children_unread = true;
    pane.failures = vec![format!("AXChildren[{at}]: Gone")];
    let refused = screen_of(&recording).expect_err("no screen in the part read");
    assert!(
        matches!(&refused, Error::NotFound { message, .. }
            if message.contains("before an element went away")),
        "{refused:?}"
    );
}

/// The frame of the view that holds the closed device's lit screen.
const LIT_VIEW: [f64; 4] = [1016.0, 1054.0, 474.0, 686.0];

/// The view around the lit screen is itself a plain group of the window's shape (474 by 686
/// points around an app window of 466 by 678, within `SHAPE_TOLERANCE`), and holds the marked
/// group as its child: the search reads it as a plain candidate and finds the marked group
/// inside it, so a cut of the view's own list is the candidate's (`docs/gaps.md`, a cut inside a
/// plain wrapper).
#[test]
fn the_lit_screens_view_is_itself_of_the_windows_shape() {
    let recording = read(&CONTROLS_UPRIGHT);
    let size = request(&recording).size;
    let view = elements(&recording)
        .into_iter()
        .find(|element| element.frame == Some(LIT_VIEW))
        .expect("the lit screen's view");
    assert_eq!(
        (view.role.as_str(), view.subrole.as_deref(), view.depth),
        ("AXGroup", Some("AXHostingView"), 6)
    );
    let frame = view.point_frame().expect("a frame");
    assert!(tree::screen_scale(frame, size).is_some());
    assert!(view.children.iter().any(is_lit_screen));
}

/// A frame the recording holds as failed fails again wherever it is read: the search's facts and
/// the frame read again once the walk is done alike.
#[test]
fn a_recorded_frame_failure_fails_each_frame_read() {
    let mut recording = read(&CONTROLS_UPRIGHT);
    edit(&mut recording, &is_lit_screen)
        .failures
        .push("AXPosition/AXSize: Gone".to_owned());
    let index = elements(&recording)
        .iter()
        .position(|element| is_lit_screen(element))
        .expect("the lit screen");
    let mut windows = RecordedWindows::new(&recording);
    assert_eq!(
        WindowTree::frame(&mut windows, &index),
        Err(ProviderError::Gone)
    );
    assert_eq!(
        WindowTree::facts(&mut windows, &index),
        Err(ProviderError::Gone)
    );
}

/// The window's identity texts replay as far as the identity reads them, one unit past its limit,
/// so a text too long to read names something else; the walk reads an element's identifier cut
/// at the outline's limit, as the Mac's walk does.
#[test]
fn identity_texts_replay_as_far_as_the_identity_reads_them() {
    let mut recording = read(&CONTROLS_UPRIGHT);
    recording.windows[0].identifier = Some("x".repeat(accessibility::IDENTITY_TEXT_LIMIT + 1));
    let refused = screen_of(&recording).expect_err("a text too long names something else");
    assert!(matches!(refused, Error::NotFound { .. }), "{refused:?}");
    let mut recording = read(&CONTROLS_UPRIGHT);
    recording.windows[0]
        .failures
        .push("AXDocument: Timeout".to_owned());
    let failed = screen_of(&recording).expect_err("an identity text that did not answer");
    assert!(matches!(failed, Error::Timeout { .. }), "{failed:?}");
    let mut element = RecordedElement::default();
    element.identifier = Some("y".repeat(OUTLINE_TEXT_LIMIT + 5));
    assert_eq!(
        element
            .screen_element()
            .identifier
            .map(|identifier| identifier.chars().count()),
        Some(OUTLINE_TEXT_LIMIT)
    );
}

/// An app that never commits a window, on a virtual timeline each request moves 7 ms on: the
/// wait asks it only while its deadline is ahead, each pause is no longer than the time left, and
/// it gives up once the deadline has passed. With a deadline of 130 ms and a poll of 100 ms the
/// second pause starts at 114 ms, so a pause of a whole poll would end at 214 ms.
#[test]
fn the_wait_for_a_committed_window_keeps_to_its_deadline() {
    let clock = ManualClock::new();
    let started = clock.now();
    let within = Duration::from_millis(130);
    let deadline = started + within;
    let asked: Arc<CrossThreadMutex<Vec<Instant>>> = Arc::default();
    let log = Arc::clone(&asked);
    let agent_clock = clock.clone();
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME],
        Box::new(move |_, _| {
            log.lock().push(agent_clock.now());
            agent_clock.advance(Duration::from_millis(7));
            Reply::Result(json!({ "windows": [] }))
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let mut pauses: Vec<(Duration, Duration)> = Vec::new();
    let waited = wait_for_committed_window_on(&mut driver, within, &clock, |pause| {
        pauses.push((pause, deadline.saturating_duration_since(clock.now())));
        clock.advance(pause);
    });
    assert!(matches!(waited, Err(Error::Timeout { .. })), "{waited:?}");
    assert!(clock.now() >= deadline, "it gave up before its deadline");
    for (pause, left) in &pauses {
        assert!(pause <= left, "paused {pause:?} with {left:?} left");
    }
    let asked = asked.lock().clone();
    assert_eq!(asked.len(), 2, "{asked:?}");
    for at in asked {
        assert!(at < deadline, "asked {:?} in", at.duration_since(started));
    }
}

/// A chain of `levels` elements below the root, each read with a frame and a failure, the
/// deepest a recording holds; or a root with `levels` children, none below them. `fails` makes
/// the root's list fail at that index; `refuses` answers the permission taken back there;
/// `read_fails` refuses the read of the element of that number.
struct Synthetic {
    levels: usize,
    flat: bool,
    fails: Option<(usize, ProviderError)>,
    refuses: bool,
    read_fails: Option<usize>,
}

impl Synthetic {
    fn new(levels: usize, flat: bool) -> Self {
        Self {
            levels,
            flat,
            fails: None,
            refuses: false,
            read_fails: None,
        }
    }
}

/// The refusal a [`Synthetic`] source answers.
fn refused() -> Error {
    accessibility::untrusted()
}

impl RecordSource for Synthetic {
    type Element = usize;

    fn read(&mut self, element: &usize) -> flui_driver::Result<RecordedElement> {
        if self.read_fails == Some(*element) {
            return Err(refused());
        }
        let mut read = RecordedElement::default();
        "AXGroup".clone_into(&mut read.role);
        read.frame = Some([0.0, 0.0, 10.0, 10.0]);
        read.failures = vec!["AXHelp: Timeout".to_owned()];
        Ok(read)
    }

    fn child_at(&mut self, parent: &usize, index: usize) -> Result<Option<usize>, ProviderError> {
        if let Some((at, error)) = &self.fails
            && *parent == 0
            && index == *at
        {
            return Err(error.clone());
        }
        Ok(if self.flat {
            (*parent == 0 && index < self.levels).then_some(index + 1)
        } else {
            (index == 0 && *parent < self.levels).then_some(parent + 1)
        })
    }

    fn refusal(&mut self) -> Option<Error> {
        self.refuses.then(refused)
    }
}

/// The recorder charges the root against its budget too: a window of thirty children recorded
/// within ten elements holds ten, the root among them at depth 0, its list marked unread where
/// the budget stopped it, after the child it could not take.
#[test]
fn a_recording_keeps_to_its_node_budget_root_included() {
    let mut source = Synthetic::new(30, true);
    let window = record_tree(&mut source, &0, 10).expect("recorded");
    assert_eq!(window.depth, 0);
    assert_eq!(window.descendants().count(), 10);
    assert!(window.children_unread);
    assert_eq!(
        window.child_count, 10,
        "listed to the child it could not take"
    );
    assert!(window.children.iter().all(|child| child.depth == 1));
    let whole = record_tree(&mut source, &0, 31).expect("recorded");
    assert_eq!(whole.descendants().count(), 31);
    assert_eq!(whole.child_count, 30);
    assert!(!whole.children_unread);
}

/// A child list that fails is cut there, its failure kept with its kind and index, so a replay
/// cuts it the same way; the children read before it are kept.
#[test]
fn a_child_list_that_fails_is_recorded_cut_with_its_failure() {
    let mut source = Synthetic::new(5, true);
    source.fails = Some((2, ProviderError::Timeout));
    let window = record_tree(&mut source, &0, usize::MAX).expect("recorded");
    assert_eq!(window.children.len(), 2);
    assert_eq!(window.child_count, 2);
    assert!(window.children_unread);
    assert_eq!(
        window.failures,
        ["AXHelp: Timeout", "AXChildren[2]: Timeout"]
    );
    assert_eq!(window.child_at(2), Err(ProviderError::Timeout));
}

/// The permission taken back ends the recording, whether a list or an element's read meets it.
#[test]
fn a_refusal_ends_the_recording() {
    let mut source = Synthetic::new(5, true);
    source.fails = Some((2, ProviderError::Failed("-25211".to_owned())));
    source.refuses = true;
    let refusal = record_tree(&mut source, &0, usize::MAX).expect_err("refused at the list");
    assert!(matches!(refusal, Error::NotSupported { .. }), "{refusal:?}");
    let mut source = Synthetic::new(5, false);
    source.read_fails = Some(3);
    let refusal = record_tree(&mut source, &0, usize::MAX).expect_err("refused at a read");
    assert!(matches!(refusal, Error::NotSupported { .. }), "{refusal:?}");
}

/// The recorder reads to `RECORD_MAX_DEPTH` and no deeper, and a recording of an element at
/// that depth, with a frame and a failure, reads back: `serde_json` reads at most 128 nested
/// containers.
#[test]
fn a_recording_to_the_depth_bound_reads_back() {
    let mut source = Synthetic::new(RECORD_MAX_DEPTH + 10, false);
    let window = record_tree(&mut source, &0, usize::MAX).expect("recorded");
    let depths: Vec<usize> = window.descendants().map(|element| element.depth).collect();
    assert_eq!(depths, (0..=RECORD_MAX_DEPTH).collect::<Vec<usize>>());
    let deepest = window
        .descendants()
        .max_by_key(|element| element.depth)
        .expect("the chain");
    assert!(deepest.children_unread);
    let recording = SimulatorRecording {
        host: "DeviceHub".to_owned(),
        xcode: "Xcode 27.1".to_owned(),
        device: RecordedDevice::new(
            "E88EB9B1-F85B-461B-AFB8-96B6DBDA227D",
            "iPhone Duo",
            "com.apple.CoreSimulator.SimRuntime.iOS-27-1",
            "com.apple.CoreSimulator.SimDeviceType.iPhone-Duo",
            "Booted",
        ),
        shows: "a chain to the depth bound".to_owned(),
        placement: None,
        app: None,
        windows: vec![window],
    };
    let written = serde_json::to_string_pretty(&recording).expect("written");
    let read_back: SimulatorRecording = serde_json::from_str(&written).expect("read back");
    assert_eq!(read_back, recording);
}

/// A driver attached to an app that answers `window.list` with each of `lists` in turn (its last
/// one from then on) and a read of the window with each of `reads` in turn.
fn app_answering(lists: Vec<Reply>, reads: Vec<Reply>) -> (ScriptedAgent, Driver) {
    let mut lists = lists.into_iter();
    let mut last_list = Reply::Result(json!({ "windows": [] }));
    let mut reads = reads.into_iter();
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::WindowSnapshot::NAME],
        Box::new(move |name, _| {
            if name == method::WindowList::NAME {
                if let Some(next) = lists.next() {
                    last_list = next;
                }
                last_list.clone()
            } else {
                reads
                    .next()
                    .unwrap_or_else(|| Reply::Error(ErrorObject::new(ErrorCode::Busy, "busy")))
            }
        }),
    )
    .expect("the stand-in binds its endpoint");
    let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    (agent, driver)
}

/// The wait on the OS clock gives up once its deadline has passed, a deadline of none at once.
#[test]
fn the_wait_on_the_os_clock_gives_up_at_its_deadline() {
    let (_agent, mut driver) = app_answering(Vec::new(), Vec::new());
    let waited = wait_for_committed_window(&mut driver, Duration::ZERO);
    assert!(matches!(waited, Err(Error::Timeout { .. })), "{waited:?}");
}

/// What the wait answers for each answer of the app: a list that fails, a list that fails when
/// the window is asked for, and a read that fails otherwise than busy each fail the wait as the
/// app answered; a read busy at first and then answered ends the wait with the window.
#[test]
fn the_wait_answers_as_the_app_does() {
    let platform = || Reply::Error(ErrorObject::new(ErrorCode::Platform, "the list failed"));
    let window = || Reply::Result(json!({ "windows": ["w1"] }));
    let no_pause = |_: Duration| {};
    let clock = ManualClock::new();
    for (lists, reads) in [
        (vec![platform()], Vec::new()),
        (vec![window(), platform()], Vec::new()),
        (vec![window()], vec![platform()]),
    ] {
        let (_agent, mut driver) = app_answering(lists, reads);
        let waited =
            wait_for_committed_window_on(&mut driver, Duration::from_secs(1), &clock, no_pause);
        assert!(matches!(waited, Err(Error::Platform { .. })), "{waited:?}");
    }
    let tree = Reply::Result(
        serde_json::to_value(Tree::new(Preorder::default(), false)).expect("a tree serializes"),
    );
    let (_agent, mut driver) = app_answering(
        vec![window()],
        vec![
            Reply::Error(ErrorObject::new(ErrorCode::Busy, "busy")),
            tree,
        ],
    );
    let ticking = ManualClock::new();
    let waited = wait_for_committed_window_on(
        &mut driver,
        Duration::from_secs(1),
        &ticking,
        |pause: Duration| ticking.advance(pause),
    );
    assert!(waited.is_ok(), "{waited:?}");
}

/// The recorded device reads as `simctl` lists one, and a recorded UDID that is none is refused,
/// never a panic.
#[test]
fn a_recorded_device_reads_back_through_the_lanes_listing() {
    let recording = read(&CONTROLS_UPRIGHT);
    let simulator = recording.device.simulator().expect("the recorded device");
    assert_eq!(simulator.udid.as_str(), recording.device.udid);
    let none = RecordedDevice::new(
        "not a udid",
        "iPhone Duo",
        "com.apple.CoreSimulator.SimRuntime.iOS-27-1",
        "com.apple.CoreSimulator.SimDeviceType.iPhone-Duo",
        "Booted",
    );
    assert!(none.simulator().is_err());
}

/// The replay serves each attribute the walk reads, the windows a recording holds, and each
/// failure under the attribute the Mac's reader names it by, in the order it asks.
#[test]
fn a_replay_serves_each_attribute_and_failure_as_recorded() {
    let mut element = RecordedElement::default();
    "AXButton".clone_into(&mut element.role);
    element.title = Some("Title".to_owned());
    element.enabled = Some(false);
    element.focused = true;
    element.selected = Some(true);
    let served = element.screen_element();
    assert_eq!(served.title.as_deref(), Some("Title"));
    assert_eq!(
        (served.enabled, served.focused, served.selected),
        (Some(false), true, Some(true))
    );

    let mut recording = read(&CONTROLS_UPRIGHT);
    let second = recording.windows[0].clone();
    recording.windows.push(second);
    let window_size = recording.windows[0].descendants().count();
    {
        let windows = RecordedWindows::new(&recording);
        assert_eq!(windows.windows(), vec![0, window_size]);
    }

    let window = &mut recording.windows[0];
    window.identifier = Some("identifier".to_owned());
    window.document = Some("document".to_owned());
    {
        let mut windows = RecordedWindows::new(&recording);
        assert_eq!(
            WindowTree::identity(&mut windows, &0).expect("the identity texts"),
            vec![Some("identifier".to_owned()), Some("document".to_owned())]
        );
    }
    recording.windows[0].failures = vec![
        "AXDocument: Gone".to_owned(),
        "AXIdentifier: Timeout".to_owned(),
    ];
    {
        let mut windows = RecordedWindows::new(&recording);
        let failed = WindowTree::identity(&mut windows, &0).expect_err("the identity failed");
        assert!(
            matches!(failed, Error::Timeout { .. }),
            "the identifier is asked first: {failed:?}"
        );
    }
    recording.windows[0].failures = vec!["AXRole: Timeout".to_owned()];
    recording.windows[0].children.clear();
    recording.windows[0]
        .children
        .push(RecordedElement::default());
    recording.windows[0].children[0].failures = vec!["AXHelp: Gone".to_owned()];
    let mut windows = RecordedWindows::new(&recording);
    assert_eq!(
        WindowTree::facts(&mut windows, &0),
        Err(ProviderError::Timeout)
    );
    assert_eq!(
        ScreenSource::element(&mut windows, &1),
        Err(ProviderError::Gone)
    );
}

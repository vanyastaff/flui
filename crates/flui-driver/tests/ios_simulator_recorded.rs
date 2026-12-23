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

use flui_driver::lane::ios_simulator::accessibility::{
    self, HostScreen, PointFrame, ScreenElement, ScreenRequest, WindowIdentity,
};
use flui_driver::lane::ios_simulator::device::{self, Udid};
use flui_driver::lane::ios_simulator::roles::{self, ROLES, SCREEN_SUBROLE};
use flui_driver::lane::ios_simulator::tree::{self, Placing};
use flui_driver::projection::{Projection, ProjectionDifference};
use flui_driver::protocol::tree::Tree;
use flui_driver::testing::{RecordedElement, RecordedWindows, SimulatorRecording};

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
    let runtime = device::runtime_name(&recording.device.runtime).expect("an iOS runtime");
    ScreenRequest::new(
        format!("{} \u{2013} {runtime}", recording.device.name),
        Udid::try_new(recording.device.udid.as_str()).expect("a UDID"),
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
/// `iOSContentGroup` and, beside the wrapper, a second `iOSContentGroup` of the same children;
/// one view's groups have the lit screen's frame, the other's the other screen's, each a stale
/// frame on one of its two marked groups. No `iOSContentGroup` sits among the app's elements,
/// and the app's elements carry their `AXIdentifier`.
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
                    .is_some_and(|identifier| tree::element_of(&app.roots, identifier).is_some())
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
/// agrees with the group it sits in. What the lane needs to place them is owed (`docs/gaps.md`):
/// this pins the recorded frames it has to place.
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
    let node = tree::element_of(&app.roots, "comment").expect("the app's comment field");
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
        let node = tree::element_of(&projected.roots, identifier)
            .unwrap_or_else(|| panic!("{identifier} matched"));
        assert_eq!(node.automation_id.as_deref(), Some(identifier));
    }
    let root = &projected.roots[0];
    let keys = root
        .children
        .iter()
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

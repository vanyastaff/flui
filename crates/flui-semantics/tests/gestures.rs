//! `no_alternative` over a published tree: which action answers which gesture, and where one stops to (ADR-0596 §2).

use flui_foundation::PointerGestures;
use flui_foundation::geometry::{AxisDirection, Size};
use flui_semantics::{
    GestureClaim, HasPopup, SemanticsAction as Does, SemanticsActionHandler,
    SemanticsConfiguration, SemanticsRole,
};

use crate::fixture::{Fixture, element, placement};

/// Every gesture there is.
fn all() -> PointerGestures {
    PointerGestures::DRAG
        | PointerGestures::MULTIPOINT
        | PointerGestures::DOUBLE_TAP
        | PointerGestures::LONG_PRESS
        | PointerGestures::SECONDARY_TAP
        | PointerGestures::FORCE_PRESS
}

fn does(c: &mut SemanticsConfiguration, action: Does) {
    c.add_action(action, SemanticsActionHandler::new(|_| {}));
}

fn command(c: &mut SemanticsConfiguration) {
    c.add_custom_action("Archive", SemanticsActionHandler::new(|_| {}));
}

/// What the rule says of a claim with every gesture on element 3, which stands in element 2, which stands on the page.
fn left(
    outer: impl FnOnce(&mut SemanticsConfiguration),
    inner: impl FnOnce(&mut SemanticsConfiguration),
    is_popup: bool,
    is_held: bool,
) -> Option<String> {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Page"));
    f.add(Some(1), 2, (0.0, 0.0, 400.0, 300.0), outer);
    f.add(Some(2), 3, (0.0, 0.0, 100.0, 48.0), |c| {
        c.set_label("Card");
        inner(c);
    });
    if is_popup {
        let page = f.id_of(2);
        let page = f.owner.get_mut(page).expect("the fixture has the page");
        page.set_popup_page(true);
    }
    f.flush();
    let claim = GestureClaim {
        element: element(3).element,
        is_held,
        gestures: all(),
        shown: Size::new(100.0, 48.0),
    };
    let findings = f
        .owner
        .audit_no_alternative(placement(), &[claim], |_| true)
        .expect("the published tree reads");
    let [finding] = findings.as_slice() else {
        assert!(findings.is_empty(), "{findings:#?}");
        return None;
    };
    let (_, taken) = finding
        .detail
        .split_once(" takes a ")
        .expect("it says what is taken");
    let (taken, _) = taken.split_once(" over ").expect("and over what");
    Some(taken.to_owned())
}

const DRAGS: &str = "horizontal drag, vertical drag";
const FINGERS: &str = "gesture of several fingers";
const HOLDS: &str = "long press, secondary tap, force press";

/// Each action of the element answers the kinds of the rule's table and no others; a press answers none, and a value that
/// is only read is no way to set it.
#[test]
fn an_action_answers_its_kinds_of_gesture() {
    type Configure = fn(&mut SemanticsConfiguration);
    let all = format!("{DRAGS}, {FINGERS}, double tap, {HOLDS}");
    let rows: [(&str, Configure, Option<String>); 12] = [
        ("nothing", |_| {}, Some(all.clone())),
        (
            "a press",
            |c| {
                c.set_role(SemanticsRole::Button);
                does(c, Does::Click);
            },
            Some(all),
        ),
        ("a command", command, None),
        (
            "a step",
            |c| {
                c.set_role(SemanticsRole::Slider);
                does(c, Does::Increment);
            },
            Some(HOLDS.to_owned()),
        ),
        (
            "a value to set",
            |c| {
                c.set_role(SemanticsRole::TextInput);
                does(c, Does::SetValue);
            },
            Some(format!("double tap, {HOLDS}")),
        ),
        (
            "a value that is only read",
            |c| {
                c.set_role(SemanticsRole::TextInput);
                c.set_read_only(true);
                does(c, Does::SetValue);
            },
            Some(format!("{DRAGS}, {FINGERS}, double tap, {HOLDS}")),
        ),
        (
            "a selection to set",
            |c| {
                c.set_role(SemanticsRole::TextInput);
                does(c, Does::SetTextSelection);
            },
            Some(format!("{FINGERS}, secondary tap, force press")),
        ),
        (
            "what opens",
            |c| {
                c.set_expanded(false);
                does(c, Does::Expand);
            },
            Some(format!("{FINGERS}, double tap, {HOLDS}")),
        ),
        (
            "a context menu",
            |c| does(c, Does::ShowContextMenu),
            Some(format!("{DRAGS}, {FINGERS}, double tap")),
        ),
        (
            "a menu that is named",
            |c| c.set_has_popup(HasPopup::Menu),
            Some(format!("{DRAGS}, {FINGERS}, double tap")),
        ),
        (
            "a scroll down",
            |c| does(c, Does::ScrollDown),
            Some(format!("horizontal drag, {FINGERS}, double tap, {HOLDS}")),
        ),
        (
            "a scroll to the side",
            |c| does(c, Does::ScrollLeft),
            Some(format!("vertical drag, {FINGERS}, double tap, {HOLDS}")),
        ),
    ];
    for (name, configure, expected) in rows {
        assert_eq!(left(|_| {}, configure, false, false), expected, "{name}");
        if name != "a press" && name != "nothing" {
            assert_eq!(
                left(configure, |_| {}, false, false),
                expected,
                "{name}, around the element"
            );
        }
    }
}

/// What stands around a scroll view, a dialog or a popup says nothing of a gesture inside it, whether or not the view has
/// an end, but for a scroll, which answers along its own axis.
#[test]
fn a_command_of_a_scroll_view_a_dialog_or_a_popup_is_its_own() {
    type Configure = fn(&mut SemanticsConfiguration);
    let around = |boundary: Configure, is_popup| {
        let mut f = Fixture::new();
        f.add(None, 1, (0.0, 0.0, 400.0, 300.0), command);
        f.add(Some(1), 2, (0.0, 0.0, 400.0, 300.0), boundary);
        f.add(Some(2), 3, (0.0, 0.0, 100.0, 48.0), |c| c.set_label("Card"));
        if is_popup {
            let page = f.id_of(2);
            let page = f.owner.get_mut(page).expect("the fixture has the page");
            page.set_popup_page(true);
        }
        f.flush();
        let claim = GestureClaim {
            element: element(3).element,
            is_held: false,
            gestures: PointerGestures::DRAG,
            shown: Size::new(100.0, 48.0),
        };
        f.owner
            .audit_no_alternative(placement(), &[claim], |_| true)
            .expect("the published tree reads")
            .into_iter()
            .map(|finding| finding.detail)
            .collect::<Vec<String>>()
    };
    let rows: [(&str, Configure, bool, Option<&str>); 7] = [
        ("a group", |c| c.set_label("Group"), false, None),
        (
            "a dialog",
            |c| c.set_role(SemanticsRole::Dialog),
            false,
            Some(DRAGS),
        ),
        (
            "an alert",
            |c| c.set_role(SemanticsRole::AlertDialog),
            false,
            Some(DRAGS),
        ),
        ("a popup", |c| c.set_label("Menu"), true, Some(DRAGS)),
        (
            "a list whose rows all show",
            |c| {
                c.set_role(SemanticsRole::ScrollView);
                c.set_scroll_axis_direction(AxisDirection::TopToBottom);
                c.set_scroll_extent_min(0.0);
                c.set_scroll_extent_max(0.0);
                c.set_scroll_position(0.0);
            },
            false,
            Some("horizontal drag"),
        ),
        (
            "a list to the side without an end",
            |c| {
                c.set_role(SemanticsRole::ScrollView);
                c.set_scroll_axis_direction(AxisDirection::RightToLeft);
                c.set_scroll_extent_min(f64::NEG_INFINITY);
                c.set_scroll_extent_max(f64::INFINITY);
                does(c, Does::ScrollLeft);
                does(c, Does::ScrollRight);
            },
            false,
            Some("vertical drag"),
        ),
        (
            "a scroll view that says no more",
            |c| c.set_role(SemanticsRole::ScrollView),
            false,
            Some(DRAGS),
        ),
    ];
    for (name, boundary, is_popup, expected) in rows {
        let found = around(boundary, is_popup);
        match expected {
            None => assert!(found.is_empty(), "{name}: {found:#?}"),
            Some(taken) => assert!(
                matches!(&*found, [one] if one.contains(&format!(" takes a {taken} over "))),
                "{name}: {found:#?}"
            ),
        }
    }
}

/// What is disabled, or under what is, takes nothing. A detector that holds a disabled element is not that element.
#[test]
fn a_disabled_element_takes_no_gesture_and_a_detector_around_it_does() {
    let off = |c: &mut SemanticsConfiguration| {
        c.set_role(SemanticsRole::Button);
        c.set_enabled(Some(false));
    };
    assert_eq!(left(|_| {}, off, false, false), None, "on it");
    assert_eq!(left(off, |_| {}, false, false), None, "under it");
    assert_eq!(
        left(off, |_| {}, false, true),
        None,
        "around what is under it"
    );
    assert!(left(|_| {}, off, false, true).is_some(), "around it");
}

/// A detector that holds a box no reader is told of is judged by the element around it: a disabled button that holds a
/// detector takes nothing.
#[test]
fn a_detector_held_by_a_disabled_element_takes_nothing() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Page"));
    f.add(Some(1), 2, (0.0, 0.0, 100.0, 48.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Save");
        c.set_enabled(Some(false));
    });
    f.add(Some(2), 3, (0.0, 0.0, 100.0, 48.0), |_| {});
    f.flush();
    let claim = GestureClaim {
        element: element(3).element,
        is_held: true,
        gestures: PointerGestures::DRAG,
        shown: Size::new(100.0, 48.0),
    };
    let findings = f
        .owner
        .audit_no_alternative(placement(), &[claim], |_| true)
        .expect("the published tree reads");
    assert!(findings.is_empty(), "{findings:#?}");
}

/// The box around a menu has no name of its own, and is a node a reader meets all the same.
///
/// Red-check: make it a node that is looked through.
/// ```diff
/// src/accesskit_translation.rs
/// -        || has_action(actions, SemanticsAction::ShowContextMenu)
/// +        || false
/// ```
#[test]
fn an_unnamed_box_with_a_menu_answers_the_gestures_that_open_it() {
    let opens = |c: &mut SemanticsConfiguration| does(c, Does::ShowContextMenu);
    let taken = left(opens, |_| (), false, true).expect("the drags are left");
    assert!(!taken.contains(HOLDS), "{taken}");
    let taken = left(|_| (), |_| (), false, true).expect("everything is left");
    assert!(taken.contains(HOLDS), "{taken}");
}

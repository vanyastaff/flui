//! The accessibility rules over a published tree, through the public API:
//! an interactive element with no name, and one of which a pointer reaches less than
//! the minimum target.

use flui_foundation::RenderId;
use flui_foundation::geometry::{AxisDirection, Rect, Size};
use flui_protocol::audit::AuditRule;
use flui_semantics::{
    HasPopup, MinimumTarget, SemanticsAction, SemanticsConfiguration, SemanticsRole, Toggled,
};

use crate::fixture::{Fixture, element, element_of, placement};

/// A button that does something when invoked.
fn button(c: &mut SemanticsConfiguration, label: Option<&'static str>) {
    c.set_role(SemanticsRole::Button);
    if let Some(label) = label {
        c.set_label(label);
    }
    c.add_action(
        SemanticsAction::Click,
        flui_semantics::SemanticsActionHandler::new(|_| {}),
    );
}

/// The answer of a caller where nothing cuts a target.
#[expect(clippy::unnecessary_wraps, reason = "the answer the rule asks for")]
fn whole(_: RenderId, rect: Rect<f64>) -> Option<Size> {
    Some(rect.size())
}

/// The answer for [`window`]: its list leaves 30 px of 12 across, and its frame 14 px of 14 down.
#[expect(clippy::unnecessary_wraps, reason = "the answer the rule asks for")]
fn revealed_in_window(id: RenderId, rect: Rect<f64>) -> Option<Size> {
    let element = element_of(id);
    Some(match rect.size() {
        size if element == self::element(12) => Size::new(30.0, size.height),
        size if element == self::element(14) => Size::new(size.width, 14.0),
        size => size,
    })
}

/// Marks the node at `index` as clipping its children.
fn clipping(f: &mut Fixture, index: u32) {
    let id = f.id_of(index);
    f.owner
        .get_mut(id)
        .expect("the fixture has the clipping node")
        .set_clips_children(true);
}

/// A 400 × 300 window. Index → what it is:
///
/// ```text
///  1 window "Settings"
///   2 button, no name (10,10 60×60)
///   3 button "Save" (100,10 60×60)
///   4 button "Tiny" (10,100 20×20)
///   5 button "Roomy" (100,100 48×48)
///   6 label "Caption" (200,100 10×10): not interactive
///   7 vertical list "List" (10,200 200×50), clipping its children →
///     8 button "Half shown" (10,226 100×48): half scrolled out, 48 px once
///       revealed
///     11 button "Thin half shown" (110,235 100×30): half scrolled out, 30 px
///        once revealed
///     12 button "Wide" (180,205 100×48): partly scrolled out, and cut to
///        30 px across by the list's side, which does not scroll
///   9 button "Hidden", no name (300,10 5×5), hidden
///  10 button "Beyond" (500,10 10×10), outside the window
///  13 frame "Frame" (250,200 100×14), clipping its children, not scrolling →
///     14 button "Cut" (250,200 100×60): cut to 14 px
///  15 horizontal list "Row" (220,100 100×50), clipping its children →
///     16 button "Half shown across" (296,100 48×50): half scrolled out, 48 px
///        once revealed
///     17 button "Thin across" (300,100 30×50): partly scrolled out, 30 px
///        once revealed
/// ```
fn window() -> Fixture {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_label("Settings");
    });
    f.add(Some(1), 2, (10.0, 10.0, 60.0, 60.0), |c| button(c, None));
    f.add(Some(1), 3, (100.0, 10.0, 60.0, 60.0), |c| {
        button(c, Some("Save"));
    });
    f.add(Some(1), 4, (10.0, 100.0, 20.0, 20.0), |c| {
        button(c, Some("Tiny"));
    });
    f.add(Some(1), 5, (100.0, 100.0, 48.0, 48.0), |c| {
        button(c, Some("Roomy"));
    });
    f.add(Some(1), 6, (200.0, 100.0, 10.0, 10.0), |c| {
        c.set_label("Caption");
    });
    f.add(Some(1), 7, (10.0, 200.0, 200.0, 50.0), |c| {
        c.set_role(SemanticsRole::ScrollView);
        c.set_label("List");
        c.set_scroll_position(0.0);
    });
    clipping(&mut f, 7);
    f.add(Some(7), 8, (10.0, 226.0, 100.0, 48.0), |c| {
        button(c, Some("Half shown"));
    });
    f.add(Some(7), 11, (110.0, 235.0, 100.0, 30.0), |c| {
        button(c, Some("Thin half shown"));
    });
    f.add(Some(7), 12, (180.0, 205.0, 100.0, 48.0), |c| {
        button(c, Some("Wide"));
    });
    f.add(Some(1), 9, (300.0, 10.0, 5.0, 5.0), |c| {
        button(c, None);
        c.set_hidden(true);
    });
    f.add(Some(1), 10, (500.0, 10.0, 10.0, 10.0), |c| {
        button(c, Some("Beyond"));
    });
    f.add(Some(1), 13, (250.0, 200.0, 100.0, 14.0), |c| {
        c.set_label("Frame");
    });
    clipping(&mut f, 13);
    f.add(Some(13), 14, (250.0, 200.0, 100.0, 60.0), |c| {
        button(c, Some("Cut"));
    });
    f.add(Some(1), 15, (220.0, 100.0, 100.0, 50.0), |c| {
        c.set_role(SemanticsRole::ScrollView);
        c.set_label("Row");
        c.set_scroll_axis_direction(AxisDirection::LeftToRight);
        c.set_scroll_position(0.0);
    });
    clipping(&mut f, 15);
    f.add(Some(15), 16, (296.0, 100.0, 48.0, 50.0), |c| {
        button(c, Some("Half shown across"));
    });
    f.add(Some(15), 17, (300.0, 100.0, 30.0, 50.0), |c| {
        button(c, Some("Thin across"));
    });
    f.flush();
    f
}

/// Each rule names exactly the elements that break it, with a detail a person
/// can act on: an unnamed button and not its named twin; an undersized target
/// and not its corrected twin. A row partly scrolled out of a list, down or
/// across, is judged by its size once revealed and reported only when that is
/// under the minimum. A target a clip that does not scroll cuts, or a list's
/// side cuts across its axis, is judged by what that clip leaves. A hidden
/// element and a label are not judged; an element outside the window is unreachable and has no size
/// to judge.
#[test]
fn each_rule_finds_the_elements_that_break_it_and_spares_their_twins() {
    let f = window();
    let minimum = MinimumTarget::try_new(44.0).expect("44 px is a minimum");
    let unnamed = f
        .owner
        .audit_unnamed(placement())
        .expect("the published tree reads");
    let undersized = f
        .owner
        .audit_target_size(minimum, placement(), revealed_in_window)
        .expect("the published tree reads");

    let unreachable = f
        .owner
        .audit_unreachable(placement())
        .expect("the published tree reads");

    type Row = (
        &'static str,
        Vec<flui_protocol::audit::AuditFinding>,
        AuditRule,
        Vec<u32>,
        &'static str,
    );
    let table: Vec<Row> = vec![
        (
            "an unnamed button, not its named twin",
            unnamed,
            AuditRule::Unnamed,
            vec![2],
            "no accessible name",
        ),
        (
            "an undersized target, a thin row scrolled partly out of each list, a row the \
             vertical list cuts across and a target a fixed clip cuts; not the roomy twin nor \
             the 48 px rows scrolled half out",
            undersized,
            AuditRule::TargetSize,
            vec![4, 11, 12, 14, 17],
            "under the platform's 44 px minimum target",
        ),
        (
            "a button past the edge of the window; not a row a list scrolls into view",
            unreachable,
            AuditRule::Unreachable,
            vec![10],
            "10 × 10 logical px at (500, 10), stands outside the window, and nothing scrolls it",
        ),
    ];
    for (name, findings, rule, expected, detail) in table {
        let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
        let wanted: Vec<_> = expected.iter().map(|&index| element(index)).collect();
        assert_eq!(nodes, wanted, "{name}: {findings:#?}");
        for finding in &findings {
            assert_eq!(finding.rule, rule, "{name}");
            assert!(
                finding.detail.contains(detail),
                "{name}: {}",
                finding.detail
            );
        }
    }
}

/// A control with no size or wholly past the window is unreachable. Spared: a row a list scrolls
/// into view, though the list does not say that it clips; a scrollable of no size; a control a clip
/// hides; one on a popup, which shows past the window, unless it is past the page of the popup too.
#[test]
fn a_control_is_unreachable_only_where_nothing_shows_it() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Page"));
    f.add(Some(1), 2, (500.0, 10.0, 48.0, 48.0), |c| {
        button(c, Some("Away"));
    });
    f.add(Some(1), 3, (5.0, 5.0, 0.0, 0.0), |c| {
        button(c, Some("Gone"));
    });
    f.add(Some(1), 4, (10.0, 100.0, 100.0, 50.0), |c| {
        c.set_label("List");
        c.set_scroll_position(0.0);
    });
    f.add(Some(4), 5, (10.0, 400.0, 100.0, 48.0), |c| {
        button(c, Some("Row"));
    });
    f.add(Some(1), 6, (0.0, 0.0, 0.0, 0.0), |c| {
        button(c, Some("Closed list"));
        c.set_scroll_position(0.0);
    });
    f.add(Some(1), 7, (500.0, 10.0, 48.0, 48.0), |c| {
        button(c, Some("Drawer"));
        c.set_hidden(true);
    });
    f.add(Some(1), 8, (10.0, 320.0, 48.0, 48.0), |c| {
        button(c, Some("Menu item"));
    });
    f.add(Some(8), 9, (10.0, 500.0, 48.0, 48.0), |c| {
        button(c, Some("Past the menu"));
    });
    f.flush();

    let popup = f.id_of(8);
    let node = f
        .owner
        .get_mut(popup)
        .expect("the fixture has the menu item");
    node.set_popup_page(true);
    f.flush();
    let findings = f
        .owner
        .audit_unreachable(placement())
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    assert_eq!(nodes, [element(2), element(3), element(9)], "{findings:#?}");
    for (finding, detail) in findings.iter().zip([
        "at (500, 10), stands outside the window",
        "laid out with no size",
        "at (10, 500), stands outside the popup",
    ]) {
        assert!(finding.detail.contains(detail), "{}", finding.detail);
    }

    let read = |index| f.owner.read_element_at(element(index).element);
    assert_eq!(read(2), Some(element(2).element), "an agent reads it");
    assert_eq!(
        read(7),
        Some(element(1).element),
        "a hidden one is named by what is above it"
    );
}

/// A finding gives the extent it judged: a row scrolled partly out its whole
/// size along the scroll axis, with no mention of a clip; a target a clip that
/// does not scroll cuts, the part that clip leaves and the bounds it was cut
/// from; a row a list's side cuts, the width the side leaves and its whole
/// height.
#[test]
fn a_target_size_finding_names_the_hit_region_inside_the_clip() {
    let f = window();
    let minimum = MinimumTarget::try_new(44.0).expect("44 px is a minimum");
    let findings = f
        .owner
        .audit_target_size(minimum, placement(), revealed_in_window)
        .expect("the published tree reads");
    let detail = |index| {
        findings
            .iter()
            .find(|finding| finding.node == element(index))
            .map_or_else(
                || panic!("no finding for {index}: {findings:#?}"),
                |finding| finding.detail.clone(),
            )
    };
    let under = "under the platform's 44 px minimum target";
    for (index, region) in [
        (4, "20 × 20 logical px"),
        (11, "100 × 30 logical px"),
        (12, "30 × 48 logical px, clipped from its 100 × 48 bounds"),
        (14, "100 × 14 logical px, clipped from its 100 × 60 bounds"),
        (17, "30 × 50 logical px"),
    ] {
        assert_eq!(
            detail(index),
            format!("this button's hit region is {region}, {under}"),
            "{index}"
        );
    }
}

/// A link that does something when clicked.
fn link(c: &mut SemanticsConfiguration, label: &'static str) {
    c.set_role(SemanticsRole::Link);
    c.set_label(label);
    c.add_action(
        SemanticsAction::Click,
        flui_semantics::SemanticsActionHandler::new(|_| {}),
    );
}

/// A 400 × 300 window. Index → what it is:
///
/// ```text
///  1 window
///   2 paragraph (10,10 300×18) →
///     3 text "Read the " (10,10 60×18)
///     4 link "terms" (70,10 40×18): inline, the line sets its height
///     5 text " first." (110,10 40×18)
///   6 paragraph (10,40 300×18) →
///     7 link "Terms" (10,40 40×18): alone in its paragraph
///   8 button "Card" (10,80 200×60) →
///     9 button "Star" (20,90 20×20): inside a card a pointer reaches
///  10 frame "Group" (10,160 200×60), not interactive →
///    11 button "Pin" (20,170 20×20)
///  12 button "Chip" (250,80 30×30) →
///    13 button "Close" (255,85 20×20): its ancestor is under the minimum too
///  14 paragraph (10,240 150×18) →
///    15 link "Docs" (10,240 40×18): beside only an image with no name
///    16 image, no name (50,240 18×18)
///  17 toolbar (200,240 150×48) →
///    18 link "Help" (200,240 40×18): beside a button, which is no text
///    19 button "Go" (250,240 48×48)
/// ```
fn exemptions() -> Fixture {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_label("Window");
    });
    f.add(Some(1), 2, (10.0, 10.0, 300.0, 18.0), |_| {});
    f.add(Some(2), 3, (10.0, 10.0, 60.0, 18.0), |c| {
        c.set_label("Read the ");
    });
    f.add(Some(2), 4, (70.0, 10.0, 40.0, 18.0), |c| link(c, "terms"));
    f.add(Some(2), 5, (110.0, 10.0, 40.0, 18.0), |c| {
        c.set_label(" first.");
    });
    f.add(Some(1), 6, (10.0, 40.0, 300.0, 18.0), |_| {});
    f.add(Some(6), 7, (10.0, 40.0, 40.0, 18.0), |c| link(c, "Terms"));
    f.add(Some(1), 8, (10.0, 80.0, 200.0, 60.0), |c| {
        button(c, Some("Card"));
    });
    f.add(Some(8), 9, (20.0, 90.0, 20.0, 20.0), |c| {
        button(c, Some("Star"));
    });
    f.add(Some(1), 10, (10.0, 160.0, 200.0, 60.0), |c| {
        c.set_label("Group");
    });
    f.add(Some(10), 11, (20.0, 170.0, 20.0, 20.0), |c| {
        button(c, Some("Pin"));
    });
    f.add(Some(1), 12, (250.0, 80.0, 30.0, 30.0), |c| {
        button(c, Some("Chip"));
    });
    f.add(Some(12), 13, (255.0, 85.0, 20.0, 20.0), |c| {
        button(c, Some("Close"));
    });
    f.add(Some(1), 14, (10.0, 240.0, 150.0, 18.0), |_| {});
    f.add(Some(14), 15, (10.0, 240.0, 40.0, 18.0), |c| link(c, "Docs"));
    f.add(Some(14), 16, (50.0, 240.0, 18.0, 18.0), |c| {
        c.set_role(SemanticsRole::Image);
    });
    f.add(Some(1), 17, (200.0, 240.0, 150.0, 48.0), |c| {
        c.set_role(SemanticsRole::Toolbar);
    });
    f.add(Some(17), 18, (200.0, 240.0, 40.0, 18.0), |c| {
        link(c, "Help");
    });
    f.add(Some(17), 19, (250.0, 240.0, 48.0, 48.0), |c| {
        button(c, Some("Go"));
    });
    f.flush();
    f
}

/// The target-size rule does not judge a link set in a run of text, whose
/// height the line sets (WCAG 2.5.8's inline exception), nor a target inside an
/// interactive ancestor whose own hit region meets the minimum. A link alone in
/// its paragraph, one whose only sibling has no name (nothing a reader speaks
/// sets its line), one beside a control that is no text (a toolbar's), a target
/// in a container that operates nothing, and a target whose interactive
/// ancestor is under the minimum too are judged.
#[test]
fn an_inline_link_and_a_target_inside_a_larger_control_are_not_judged() {
    let f = exemptions();
    let minimum = MinimumTarget::try_new(44.0).expect("44 px is a minimum");
    let findings = f
        .owner
        .audit_target_size(minimum, placement(), whole)
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    let wanted: Vec<_> = [7, 11, 12, 13, 15, 18].into_iter().map(element).collect();
    assert_eq!(nodes, wanted, "{findings:#?}");
}

/// A link with no parent, the whole of a window smaller than the minimum,
/// sits in no run of text and is judged.
#[test]
fn a_link_that_is_the_whole_tree_is_judged() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 30.0, 18.0), |c| link(c, "Open"));
    f.flush();
    let minimum = MinimumTarget::try_new(44.0).expect("44 px is a minimum");
    let findings = f
        .owner
        .audit_target_size(minimum, placement(), whole)
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    assert_eq!(nodes, [element(1)], "{findings:#?}");
}

/// An element is interactive by any action that operates it, not only
/// `invoke`: an unnamed control that advertises only `toggle`, `set_value`,
/// `select`, `expand` or `collapse` is reported, and one that only takes focus or
/// only offers a context menu (as a `SelectionArea` does on its text) is not.
#[test]
fn each_action_that_operates_a_control_makes_it_interactive() {
    let noop = || flui_semantics::SemanticsActionHandler::new(|_| {});
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_label("Form");
    });
    f.add(Some(1), 2, (10.0, 10.0, 60.0, 60.0), |c| {
        c.set_role(SemanticsRole::CheckBox);
        c.set_toggled(Some(Toggled::Off));
    });
    f.add(Some(1), 3, (100.0, 10.0, 60.0, 60.0), |c| {
        c.set_role(SemanticsRole::TextInput);
        c.add_action(SemanticsAction::SetValue, noop());
    });
    f.add(Some(1), 4, (200.0, 10.0, 60.0, 60.0), |c| {
        c.set_role(SemanticsRole::Tab);
        c.set_selected(false);
    });
    f.add(Some(1), 5, (10.0, 100.0, 60.0, 60.0), |c| {
        c.set_role(SemanticsRole::TreeItem);
        c.set_expanded(false);
        c.add_action(SemanticsAction::Expand, noop());
    });
    f.add(Some(1), 6, (100.0, 100.0, 60.0, 60.0), |c| {
        c.set_role(SemanticsRole::TreeItem);
        c.set_expanded(true);
        c.add_action(SemanticsAction::Collapse, noop());
    });
    f.add(Some(1), 7, (200.0, 100.0, 60.0, 60.0), |c| {
        c.set_role(SemanticsRole::TextInput);
        c.set_read_only(true);
        c.add_action(SemanticsAction::Focus, noop());
    });
    f.add(Some(1), 8, (10.0, 200.0, 60.0, 60.0), |c| {
        c.add_action(SemanticsAction::ShowContextMenu, noop());
    });
    f.flush();
    let findings = f
        .owner
        .audit_unnamed(placement())
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    let wanted: Vec<_> = [2, 3, 4, 5, 6].into_iter().map(element).collect();
    assert_eq!(nodes, wanted, "{findings:#?}");
    // A finding names the role in words: `check_box` reads as "check box".
    assert!(
        findings[0]
            .detail
            .starts_with("this check box has no accessible name"),
        "{}",
        findings[0].detail
    );
}

/// The controls a press operates are the button, the check box, the tab and the tree item that opens, each
/// with its render object. A field, a slider, a control that is off and a label are none.
#[test]
fn the_controls_a_press_operates_are_named_with_their_render_objects() {
    let noop = || flui_semantics::SemanticsActionHandler::new(|_| {});
    let mut f = Fixture::new();
    let at = |row: u32| (10.0, 40.0 * f64::from(row), 60.0, 30.0);
    f.add(None, 1, (0.0, 0.0, 400.0, 400.0), |c| c.set_label("Form"));
    f.add(Some(1), 2, at(0), |c| button(c, Some("Save")));
    f.add(Some(1), 3, at(1), |c| {
        c.set_role(SemanticsRole::CheckBox);
        c.set_toggled(Some(Toggled::Off));
    });
    f.add(Some(1), 4, at(2), |c| {
        c.set_role(SemanticsRole::Tab);
        c.set_selected(false);
    });
    f.add(Some(1), 5, at(3), |c| {
        c.set_role(SemanticsRole::TreeItem);
        c.set_expanded(false);
        c.add_action(SemanticsAction::Expand, noop());
    });
    f.add(Some(1), 6, at(4), |c| {
        c.set_role(SemanticsRole::TextInput);
        c.add_action(SemanticsAction::SetValue, noop());
    });
    f.add(Some(1), 7, at(5), |c| {
        c.set_role(SemanticsRole::Slider);
        c.add_action(SemanticsAction::SetValue, noop());
    });
    f.add(Some(1), 8, at(6), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Off");
        c.set_enabled(Some(false));
    });
    f.flush();
    let pressed: Vec<_> = f
        .owner
        .pressed_controls(placement().window)
        .expect("the published tree reads")
        .into_iter()
        .map(|(named, render)| (named, element_of(render)))
        .collect();
    let wanted: Vec<_> = [2, 3, 4, 5]
        .into_iter()
        .map(|index| (element(index), element(index)))
        .collect();
    assert_eq!(pressed, wanted);
}

/// A context menu makes no target: a selection region the size of the window
/// admits no small control inside it as a target inside a larger one, and a
/// selection region under the minimum is not judged.
#[test]
fn a_context_menu_region_is_no_target() {
    let menu = || flui_semantics::SemanticsActionHandler::new(|_| {});
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
        c.add_action(SemanticsAction::ShowContextMenu, menu());
    });
    f.add(Some(1), 2, (10.0, 10.0, 20.0, 20.0), |c| {
        button(c, Some("Star"));
    });
    f.add(Some(1), 3, (10.0, 100.0, 120.0, 16.0), |c| {
        c.set_label("A short line");
        c.add_action(SemanticsAction::ShowContextMenu, menu());
    });
    f.flush();
    let minimum = MinimumTarget::try_new(44.0).expect("44 px is a minimum");
    let findings = f
        .owner
        .audit_target_size(minimum, placement(), whole)
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    assert_eq!(nodes, [element(2)], "{findings:#?}");
}

/// The slider a scroll view stands for is no target: it neither shelters a small button in it nor
/// is reported where the view itself is small. A slider that scrolls nothing is judged like any
/// other control.
#[test]
fn the_slider_of_a_scroll_view_is_neither_judged_nor_a_larger_target() {
    let slider = |c: &mut SemanticsConfiguration, scrolls: bool| {
        c.set_role(SemanticsRole::Slider);
        c.set_label("Position");
        c.add_action(
            SemanticsAction::SetValue,
            flui_semantics::SemanticsActionHandler::new(|_| {}),
        );
        if scrolls {
            c.set_scroll_position(0.0);
        }
    };
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_label("Settings");
    });
    f.add(Some(1), 2, (0.0, 0.0, 200.0, 200.0), |c| slider(c, true));
    f.add(Some(2), 3, (10.0, 10.0, 20.0, 20.0), |c| {
        button(c, Some("Small in a list"));
    });
    f.add(Some(1), 4, (300.0, 10.0, 20.0, 20.0), |c| slider(c, true));
    f.add(Some(1), 5, (300.0, 100.0, 20.0, 20.0), |c| slider(c, false));
    f.add(Some(1), 6, (0.0, 200.0, 100.0, 100.0), |c| slider(c, false));
    f.add(Some(6), 7, (10.0, 210.0, 20.0, 20.0), |c| {
        button(c, Some("Small in a slider"));
    });
    f.add(Some(1), 8, (200.0, 200.0, 100.0, 100.0), |c| {
        c.set_role(SemanticsRole::ScrollView);
        c.set_label("A wheel that loops");
    });
    f.add(Some(8), 9, (0.0, 0.0, 20.0, 20.0), |c| slider(c, false));
    f.flush();
    let minimum = MinimumTarget::try_new(44.0).expect("44 px is a minimum");
    let findings = f
        .owner
        .audit_target_size(minimum, placement(), whole)
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    assert_eq!(nodes, [element(3), element(5)], "{findings:#?}");
}

/// A popup shows past the window, so a small control on one is judged there, and the same control
/// under no popup is not, nor one that a list on the popup hides now. A popup opened from that list
/// shows past it. One laid out with no size is what
/// the rule of unreachable elements finds.
#[test]
fn a_small_control_past_the_window_is_judged_on_a_popup_alone() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_label("Settings");
    });
    f.add(Some(1), 2, (500.0, 10.0, 20.0, 20.0), |c| {
        button(c, Some("On a popup"));
    });
    f.add(Some(1), 3, (500.0, 100.0, 20.0, 20.0), |c| {
        button(c, Some("Lost"));
    });
    f.add(Some(1), 4, (500.0, 200.0, 0.0, 20.0), |c| {
        button(c, Some("Without a size on a popup"));
    });
    f.add(Some(1), 5, (500.0, 220.0, 100.0, 50.0), |c| {
        c.set_label("List on a popup");
    });
    clipping(&mut f, 5);
    f.add(Some(5), 6, (500.0, 280.0, 20.0, 20.0), |c| {
        button(c, Some("Scrolled out of the list"));
    });
    f.add(Some(5), 7, (700.0, 10.0, 20.0, 20.0), |c| {
        button(c, Some("On a popup opened from the list"));
    });
    for popup in [2, 4, 5, 7] {
        let page = f.id_of(popup);
        let page = f.owner.get_mut(page).expect("the fixture has the page");
        page.set_popup_page(true);
    }
    f.flush();
    let minimum = MinimumTarget::try_new(44.0).expect("44 px is a minimum");
    let findings = f
        .owner
        .audit_target_size(minimum, placement(), whole)
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    assert_eq!(nodes, [element(2), element(7)], "{findings:#?}");
}

/// A minimum that is not a finite positive extent is refused, one met to
/// within half a hundredth of a pixel admits the region, and a region with a
/// non-finite extent is not.
#[test]
fn a_minimum_target_is_a_finite_positive_extent() {
    for refused in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(MinimumTarget::try_new(refused).is_none(), "{refused}");
    }
    let minimum = MinimumTarget::try_new(24.0).expect("24 px is a minimum");
    assert!(minimum.admits(24.0, 24.0));
    assert!(!minimum.admits(23.9, 24.0));
    // An edge read back from a published tree went to device pixels and back.
    let there_and_back = |edge: f64| edge * 1.3 / 1.3;
    let read_back = there_and_back(31.0) - there_and_back(7.0);
    assert!(minimum.admits(read_back, read_back));
    // Within half a hundredth of the minimum is the minimum: round-off, never
    // a smaller target a device draws.
    assert!(minimum.admits(23.996, 23.996));
    assert!(
        minimum.admits(24.0 - 0.005, 24.0 - 0.005),
        "the tolerance holds at half a hundredth exactly"
    );
    assert!(!minimum.admits(23.994, 24.0));
    assert!(!minimum.admits(24.0, 23.994));
    for (width, height) in [
        (24.0, f64::NAN),
        (f64::NAN, 24.0),
        (f64::INFINITY, 24.0),
        (24.0, f64::INFINITY),
        (f64::INFINITY, f64::INFINITY),
    ] {
        assert!(
            !minimum.admits(width, height),
            "a {width} × {height} region is not admitted"
        );
    }
}

/// The keyboard reaches a control that takes the focus, one that publishes the keys that do the same,
/// and one in what names the key that opens its commands as a menu, but not one under any other key.
/// Spared too: a disabled control, and a tab and a check box with no handler.
#[test]
fn a_control_with_no_focus_and_no_keys_is_out_of_the_keyboards_reach() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Page"));
    f.add(Some(1), 2, (0.0, 0.0, 48.0, 48.0), |c| {
        button(c, Some("Pointer only"));
    });
    f.add(Some(1), 3, (50.0, 0.0, 48.0, 48.0), |c| {
        button(c, Some("Focusable"));
        c.add_action(
            SemanticsAction::Focus,
            flui_semantics::SemanticsActionHandler::new(|_| {}),
        );
    });
    f.add(Some(1), 4, (100.0, 0.0, 48.0, 48.0), |c| {
        button(c, Some("Disabled"));
        c.set_enabled(Some(false));
    });
    f.add(Some(1), 5, (150.0, 0.0, 48.0, 48.0), |c| {
        button(c, Some("Dismiss"));
        c.set_keyboard_shortcut("Escape");
    });
    f.add(Some(1), 6, (0.0, 50.0, 200.0, 48.0), |c| {
        c.set_keyboard_shortcut("Shift+F10");
        c.set_has_popup(HasPopup::Menu);
    });
    f.add(Some(6), 7, (0.0, 0.0, 48.0, 48.0), |c| {
        button(c, Some("Copy"));
    });
    f.add(Some(1), 8, (0.0, 100.0, 200.0, 48.0), |c| {
        c.set_role(SemanticsRole::Toolbar);
        c.set_keyboard_shortcut("Control+S");
    });
    f.add(Some(8), 9, (0.0, 0.0, 48.0, 48.0), |c| {
        button(c, Some("Share"));
    });
    let tab = |c: &mut SemanticsConfiguration, name: &str| {
        c.set_role(SemanticsRole::Tab);
        c.set_label(name);
        c.set_selected(false);
    };
    f.add(Some(1), 10, (0.0, 150.0, 48.0, 48.0), |c| {
        tab(c, "Shown only");
    });
    f.add(Some(1), 12, (150.0, 150.0, 48.0, 48.0), |c| {
        c.set_role(SemanticsRole::CheckBox);
        c.set_label("Shown only");
        c.set_toggled(Some(Toggled::On));
    });
    f.add(Some(1), 11, (50.0, 150.0, 48.0, 48.0), |c| {
        tab(c, "Pointer only");
        c.add_action(
            SemanticsAction::Click,
            flui_semantics::SemanticsActionHandler::new(|_| {}),
        );
    });
    f.flush();
    let findings = f
        .owner
        .audit_no_keyboard(placement())
        .expect("the published tree reads");
    let nodes: Vec<_> = findings.iter().map(|finding| finding.node).collect();
    assert_eq!(
        nodes,
        [element(2), element(9), element(11)],
        "{findings:#?}"
    );
    for finding in &findings {
        assert_eq!(finding.rule, AuditRule::NoKeyboard);
        assert!(
            finding.detail.contains(" takes no focus, so no key"),
            "{}",
            finding.detail
        );
    }
}

//! The facts that decide whether input can reach an element (ADR-0238, R11),
//! through the public API: attached, visible, stable, enabled and receiving,
//! and the render-to-semantics mapping behind the last.

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_protocol::{
    act::Actionability, act::ActionabilityCheck, geometry::LogicalPoint, geometry::LogicalRect,
    tree::ElementRef,
};
use flui_semantics::SemanticsRole;

use crate::fixture::{Fixture, element, element_of, placement, render_id};

/// A 400 × 300 window. Index → what it is:
///
/// ```text
///  1 window "Mail"
///   2 button "Plain" (10,10 80×30)
///   3 button "Edge", half outside the window (380,10 60×30)
///   4 button "Beyond", outside the window (500,10 50×30)
///   5 button "Empty", no size (10,60 0×0)
///   6 group "Locked" (disabled) → 7 button "Child" (enabled itself)
///   8 button "Hidden" (hidden)
///   9 button "Covered" (10,200 100×40), over which sits 10 panel "Banner"
///  11 button "Card" (200,200 100×50) → 12 label "Title"
///  13 scroll view "Inbox" (310,60 80×100), clipping its children → 14
///     button "In view" (310,60 80×50), 15 "Past the edge" (310,160) and
///     16 "Beyond the edge" (310,210), both inside the window and outside
///     the scroll view
/// ```
fn window() -> Fixture {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Mail"));
    let button = |f: &mut Fixture, parent, index, label: &'static str, rect| {
        f.add(Some(parent), index, rect, |c| {
            c.set_role(SemanticsRole::Button);
            c.set_label(label);
        });
    };
    button(&mut f, 1, 2, "Plain", (10.0, 10.0, 80.0, 30.0));
    button(&mut f, 1, 3, "Edge", (380.0, 10.0, 60.0, 30.0));
    button(&mut f, 1, 4, "Beyond", (500.0, 10.0, 50.0, 30.0));
    button(&mut f, 1, 5, "Empty", (10.0, 60.0, 0.0, 0.0));
    f.add(Some(1), 6, (10.0, 100.0, 200.0, 100.0), |c| {
        c.set_role(SemanticsRole::ListBox);
        c.set_label("Locked");
        c.set_enabled(Some(false));
    });
    button(&mut f, 6, 7, "Child", (20.0, 110.0, 50.0, 20.0));
    f.add(Some(1), 8, (120.0, 10.0, 50.0, 30.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Hidden");
        c.set_hidden(true);
    });
    button(&mut f, 1, 9, "Covered", (10.0, 200.0, 100.0, 40.0));
    f.add(Some(1), 10, (10.0, 200.0, 100.0, 40.0), |c| {
        c.set_label("Banner");
    });
    f.add(Some(1), 11, (200.0, 200.0, 100.0, 50.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Card");
    });
    f.add(Some(11), 12, (210.0, 210.0, 50.0, 10.0), |c| {
        c.set_label("Title");
    });
    f.add(Some(1), 13, (310.0, 60.0, 80.0, 100.0), |c| {
        c.set_role(SemanticsRole::ScrollView);
        c.set_label("Inbox");
        c.set_scroll_position(0.0);
    });
    let inbox = f.id_of(13);
    f.owner
        .get_mut(inbox)
        .expect("the fixture has the scroll view")
        .set_clips_children(true);
    button(&mut f, 13, 14, "In view", (310.0, 60.0, 80.0, 50.0));
    button(&mut f, 13, 15, "Past the edge", (310.0, 160.0, 80.0, 50.0));
    button(
        &mut f,
        13,
        16,
        "Beyond the edge",
        (310.0, 210.0, 80.0, 50.0),
    );
    f.flush();
    f
}

fn rect(left: f64, top: f64, width: f64, height: f64) -> LogicalRect {
    LogicalRect::new(left, top, width, height)
}

/// The facts about `target`, as the agent would assemble them: where the
/// pointer lands, then what a hit-test there finds (`hit`, most specific first).
fn facts(
    f: &Fixture,
    target: ElementRef,
    previous: Option<LogicalRect>,
    hit: &[RenderId],
) -> Actionability {
    let point = f
        .owner
        .actionability_point(target, None, placement())
        .expect("the tree reads");
    f.owner
        .actionability_wire(target, point, previous, hit, placement())
        .expect("the tree reads")
        .facts
}

fn ids(indices: &[u32]) -> Vec<RenderId> {
    indices.iter().map(|&index| render_id(index, 5)).collect()
}

/// One element per row: the first check that fails, in the driver's order.
#[test]
fn the_first_failed_check_names_why_an_element_cannot_be_acted_on() {
    let f = window();
    let steady = Some(rect(10.0, 10.0, 80.0, 30.0));
    type Row = (
        &'static str,
        ElementRef,
        Option<LogicalRect>,
        Vec<RenderId>,
        Option<ActionabilityCheck>,
    );
    let table: Vec<Row> = vec![
        ("actionable", element(2), steady, ids(&[2, 1]), None),
        (
            "in its scroll view",
            element(14),
            Some(rect(310.0, 60.0, 80.0, 50.0)),
            ids(&[14, 13, 1]),
            None,
        ),
        (
            "past its scroll view's edge, inside the window",
            element(15),
            Some(rect(310.0, 160.0, 80.0, 50.0)),
            ids(&[1]),
            Some(ActionabilityCheck::Visible),
        ),
        (
            "beyond the row past the edge",
            element(16),
            Some(rect(310.0, 210.0, 80.0, 50.0)),
            ids(&[1]),
            Some(ActionabilityCheck::Visible),
        ),
        (
            "not in the tree",
            element(50),
            steady,
            ids(&[2]),
            Some(ActionabilityCheck::Attached),
        ),
        (
            "outside the window",
            element(4),
            None,
            ids(&[1]),
            Some(ActionabilityCheck::Visible),
        ),
        (
            "no size",
            element(5),
            None,
            ids(&[1]),
            Some(ActionabilityCheck::Visible),
        ),
        (
            "hidden",
            element(8),
            None,
            ids(&[1]),
            Some(ActionabilityCheck::Visible),
        ),
        (
            "no earlier reading to compare",
            element(2),
            None,
            ids(&[2]),
            Some(ActionabilityCheck::Stable),
        ),
        (
            "moved since the earlier reading",
            element(2),
            Some(rect(10.0, 14.0, 80.0, 30.0)),
            ids(&[2]),
            Some(ActionabilityCheck::Stable),
        ),
        (
            "a disabled ancestor",
            element(7),
            Some(rect(20.0, 110.0, 50.0, 20.0)),
            ids(&[7, 6]),
            Some(ActionabilityCheck::Enabled),
        ),
        (
            "covered by a node over it",
            element(9),
            Some(rect(10.0, 200.0, 100.0, 40.0)),
            ids(&[10, 1]),
            Some(ActionabilityCheck::Receives),
        ),
        (
            "nothing hit at all",
            element(2),
            steady,
            Vec::new(),
            Some(ActionabilityCheck::Receives),
        ),
    ];
    for (row, target, previous, hit, expected) in table {
        let found = facts(&f, target, previous, &hit);
        assert_eq!(found.first_failed(), expected, "{row}: {found:?}");
    }
}

#[test]
fn what_covers_the_point_is_named_by_its_outline() {
    let f = window();
    let covered = facts(&f, element(9), None, &ids(&[10, 1]));
    assert!(!covered.receives);
    let line = covered.covered_by.expect("the banner covers it");
    assert!(line.starts_with("- "), "{line}");
    assert!(line.contains("\"Banner\""), "{line}");
    assert!(!line.contains('\n'), "one line: {line:?}");

    // Nothing the tree shows was hit: nothing to name.
    let nothing = facts(&f, element(9), None, &ids(&[40, 41]));
    assert!(!nothing.receives);
    assert_eq!(nothing.covered_by, None);
}

/// The pointer reaches the first render object of the path that the tree
/// shows: a render object with no node of its own passes it up the path, and a
/// node below the element is the element.
#[test]
fn the_hit_maps_to_the_nearest_node_the_tree_shows() {
    let f = window();
    let table: Vec<(&str, ElementRef, Vec<RenderId>, bool)> = vec![
        (
            "the element's own render object",
            element(11),
            ids(&[11, 1]),
            true,
        ),
        ("a node below it", element(11), ids(&[12, 11, 1]), true),
        (
            "a render object with no node, then it",
            element(11),
            ids(&[30, 31, 11, 1]),
            true,
        ),
        ("an ancestor of it", element(12), ids(&[11, 1]), false),
        ("the window behind", element(11), ids(&[30, 1]), false),
        ("a sibling", element(11), ids(&[2, 1]), false),
    ];
    for (row, target, hit, receives) in table {
        let found = facts(&f, target, Some(rect_of(target)), &hit);
        assert_eq!(found.receives, receives, "{row}: {found:?}");
    }
}

/// A 400 × 300 window holding regions, which a render object authors with no
/// node of its own (the links and text of a paragraph) or beside its own node:
///
/// ```text
///  1 window "Mail"
///    link "terms" (10,10 40×20) and link "privacy" (60,10 50×20), both
///      authored by render object 20, which has no node, and a hidden
///      region (150,120 20×10) it authors inside 21
///   21 group "Help" (10,100 200×40) → link "help" (20,110 40×20), authored
///      by 21 itself
///    text "read the" (10,200 240×20), link "wrapped" on (250,200 140×20)
///      and (10,220 50×20), and text "below" (60,220 240×20), all authored
///      by render object 22, which has no node
/// ```
struct Regions {
    f: Fixture,
    terms: ElementRef,
    privacy: ElementRef,
    help: ElementRef,
    above: ElementRef,
    wrapped: ElementRef,
    below: ElementRef,
}

fn regions() -> Regions {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Mail"));
    let link = |label: &'static str| {
        move |c: &mut flui_semantics::SemanticsConfiguration| {
            c.set_role(SemanticsRole::Link);
            c.set_label(label);
        }
    };
    let text = |label: &'static str| {
        move |c: &mut flui_semantics::SemanticsConfiguration| c.set_label(label)
    };
    let terms = f.add_region(1, 20, (10.0, 10.0, 40.0, 20.0), link("terms"));
    let privacy = f.add_region(1, 20, (60.0, 10.0, 50.0, 20.0), link("privacy"));
    f.add(Some(1), 21, (10.0, 100.0, 200.0, 40.0), |c| {
        c.set_label("Help");
    });
    let help = f.add_region(21, 21, (20.0, 110.0, 40.0, 20.0), link("help"));
    f.add_region(1, 20, (150.0, 120.0, 20.0, 10.0), |c| {
        c.set_label("silenced");
        c.set_hidden(true);
    });
    let above = f.add_region(1, 22, (10.0, 200.0, 240.0, 20.0), text("read the"));
    let wrapped = f.add_wrapped_region(
        1,
        22,
        &[(250.0, 200.0, 140.0, 20.0), (10.0, 220.0, 50.0, 20.0)],
        link("wrapped"),
    );
    let below = f.add_region(1, 22, (60.0, 220.0, 240.0, 20.0), text("below"));
    f.flush();
    Regions {
        f,
        terms,
        privacy,
        help,
        above,
        wrapped,
        below,
    }
}

/// The row, the element aimed at, where, the hit path there, and whether the
/// pointer reaches the element.
type Row = (&'static str, ElementRef, LogicalPoint, Vec<RenderId>, bool);

fn at(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

fn assert_rows(f: &Fixture, table: Vec<Row>) {
    for (row, target, point, hit, receives) in table {
        let found = f
            .owner
            .actionability_wire(target, Some(point), None, &hit, placement())
            .expect("the tree reads")
            .facts;
        assert!(found.visible, "{row}: the element is shown: {found:?}");
        assert_eq!(found.receives, receives, "{row}: {found:?}");
    }
}

/// A pointer reaches the region its render object authored at the point, in
/// front of the render object's own node; it passes up the path where no
/// shown region of that render object lies under the point, and a region
/// that wraps is reached on its glyph boxes alone.
#[test]
fn the_hit_reaches_the_region_its_render_object_authored_at_the_point() {
    let Regions {
        f,
        terms,
        privacy,
        help,
        above,
        wrapped,
        below,
    } = regions();
    assert_rows(
        &f,
        vec![
            (
                "a region of the host",
                terms,
                at(30.0, 20.0),
                ids(&[20, 1]),
                true,
            ),
            (
                "its sibling region",
                privacy,
                at(85.0, 20.0),
                ids(&[20, 1]),
                true,
            ),
            (
                "a sibling at the point",
                privacy,
                at(30.0, 20.0),
                ids(&[20, 1]),
                false,
            ),
            (
                "the host between its regions",
                terms,
                at(55.0, 20.0),
                ids(&[20, 1]),
                false,
            ),
            (
                "a render object not on the path",
                terms,
                at(30.0, 20.0),
                ids(&[30, 1]),
                false,
            ),
            (
                "an earlier render object's own node",
                terms,
                at(30.0, 20.0),
                ids(&[21, 20, 1]),
                false,
            ),
            (
                "before the host's own node",
                help,
                at(40.0, 120.0),
                ids(&[21, 1]),
                true,
            ),
            (
                "the host's own node",
                element(21),
                at(150.0, 105.0),
                ids(&[21, 1]),
                true,
            ),
            (
                "the host under its region",
                element(21),
                at(40.0, 120.0),
                ids(&[21, 1]),
                true,
            ),
            (
                "a region beside the point",
                help,
                at(150.0, 105.0),
                ids(&[21, 1]),
                false,
            ),
            (
                "a hidden region passes the pointer up",
                element(21),
                at(155.0, 125.0),
                ids(&[20, 21, 1]),
                true,
            ),
            (
                "a wrapped link's first line",
                wrapped,
                at(320.0, 210.0),
                ids(&[22, 1]),
                true,
            ),
            (
                "a wrapped link's second line",
                wrapped,
                at(30.0, 230.0),
                ids(&[22, 1]),
                true,
            ),
            (
                "text inside a wrapped link's box",
                wrapped,
                at(150.0, 210.0),
                ids(&[22, 1]),
                false,
            ),
            (
                "the text there",
                above,
                at(150.0, 210.0),
                ids(&[22, 1]),
                true,
            ),
            (
                "text after a wrapped link",
                below,
                at(100.0, 230.0),
                ids(&[22, 1]),
                true,
            ),
        ],
    );

    let covered = f
        .owner
        .actionability_wire(
            privacy,
            Some(at(30.0, 20.0)),
            None,
            &ids(&[20, 1]),
            placement(),
        )
        .expect("the tree reads")
        .facts;
    let line = covered.covered_by.expect("the other link covers it");
    assert!(line.contains("\"terms\""), "{line}");
}

/// A pointer aimed at a link that wraps lands on its first glyph box, which
/// the link's bounds would miss: their centre lies on the text before it. The
/// facts read with no point aim there too, and the link receives it.
#[test]
fn a_pointer_aimed_at_a_wrapped_link_lands_on_its_glyphs() {
    let Regions { f, wrapped, .. } = regions();
    let glyphs = Some(LogicalPoint::new(320.0, 210.0));
    let point = f
        .owner
        .actionability_point(wrapped, None, placement())
        .expect("the tree reads");
    assert_eq!(point, glyphs);
    let facts = f
        .owner
        .actionability_wire(wrapped, None, None, &ids(&[22, 1]), placement())
        .expect("the tree reads")
        .facts;
    assert_eq!(facts.point, glyphs, "{facts:?}");
    assert!(facts.receives, "{facts:?}");
}

/// A region is reached, and visible, only on the hit rects the window shows:
/// a run with no glyphs is reached nowhere, so the paragraph-wide rect of a
/// textless label does not cover the link beside it; a link whose first box
/// is off the window is aimed at its second; one with no box shown is not
/// visible, though its bounds cross the window.
#[test]
fn a_region_is_reached_only_on_the_hit_rects_the_window_shows() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Mail"));
    let link = |label: &'static str| {
        move |c: &mut flui_semantics::SemanticsConfiguration| {
            c.set_role(SemanticsRole::Link);
            c.set_label(label);
        }
    };
    // First in the tree, so a slot-order tie-break would pick it.
    let textless = f.add_unreached_region(1, 30, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_label("Read ");
    });
    let terms = f.add_region(1, 30, (10.0, 10.0, 40.0, 20.0), link("terms"));
    let cut = f.add_wrapped_region(
        1,
        30,
        &[(410.0, 250.0, 40.0, 20.0), (10.0, 270.0, 30.0, 20.0)],
        link("cut"),
    );
    let gone = f.add_wrapped_region(
        1,
        30,
        &[(410.0, 200.0, 40.0, 20.0), (-60.0, 220.0, 30.0, 20.0)],
        link("gone"),
    );
    f.flush();
    let path = ids(&[30, 1]);
    let read = |target, point| {
        f.owner
            .actionability_wire(target, point, None, &path, placement())
            .expect("the tree reads")
            .facts
    };

    let found = read(terms, Some(at(30.0, 20.0)));
    assert!(
        found.receives,
        "the textless label does not cover the link: {found:?}"
    );
    let found = read(cut, None);
    assert_eq!(found.point, Some(at(25.0, 280.0)), "{found:?}");
    assert!(found.visible && found.receives, "{found:?}");
    for (row, target) in [("textless", textless), ("no box shown", gone)] {
        let found = read(target, None);
        assert!(found.attached, "{row}: {found:?}");
        assert!(!found.visible && found.point.is_none(), "{row}: {found:?}");
    }
}

/// Hit rects lie in the space of the node that holds them: a region is reached
/// where the spaces above it, and its own, put them.
#[test]
fn a_region_is_reached_where_its_spaces_put_its_hit_rects() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("Mail"));
    f.add(Some(1), 2, (0.0, 0.0, 400.0, 900.0), |c| {
        c.set_label("Page");
    });
    let link = |label: &'static str| {
        move |c: &mut flui_semantics::SemanticsConfiguration| {
            c.set_role(SemanticsRole::Link);
            c.set_label(label);
        }
    };
    let below = f.add_wrapped_region(
        2,
        2,
        &[(300.0, 350.0, 60.0, 20.0), (10.0, 370.0, 30.0, 20.0)],
        link("on the page"),
    );
    let beside = f.add_wrapped_region_in_space(
        1,
        1,
        &[(300.0, 10.0, 60.0, 20.0), (10.0, 30.0, 30.0, 20.0)],
        Offset::new(5.0, 40.0),
        link("beside it"),
    );
    let page = f.id_of(2);
    f.owner
        .tree_mut()
        .set_origin(page, Offset::new(0.0, -200.0));
    f.flush();
    for (target, path, expected) in [
        (below, ids(&[2, 1]), at(330.0, 160.0)),
        (beside, ids(&[1]), at(330.0, 20.0)),
    ] {
        let facts = f
            .owner
            .actionability_wire(target, None, None, &path, placement())
            .expect("the tree reads")
            .facts;
        assert_eq!(facts.point, Some(expected), "{facts:?}");
        assert!(facts.visible && facts.receives, "{facts:?}");
    }
}

/// Regions are compared in logical pixels at any device ratio.
#[test]
fn regions_are_reached_in_logical_pixels_at_any_device_ratio() {
    let Regions {
        mut f,
        privacy,
        wrapped,
        ..
    } = regions();
    f.owner.set_device_pixel_ratio(2.0);
    f.flush();
    assert_rows(
        &f,
        vec![
            (
                "a region past another's doubled box",
                privacy,
                at(85.0, 20.0),
                ids(&[20, 1]),
                true,
            ),
            (
                "a wrapped link's second line",
                wrapped,
                at(30.0, 230.0),
                ids(&[22, 1]),
                true,
            ),
        ],
    );
}

fn rect_of(target: ElementRef) -> LogicalRect {
    if target == element(11) {
        rect(200.0, 200.0, 100.0, 50.0)
    } else {
        rect(210.0, 210.0, 50.0, 10.0)
    }
}

#[test]
fn the_pointer_aims_at_the_centre_of_what_the_window_shows() {
    let f = window();
    let at = |target, point| {
        f.owner
            .actionability_point(target, point, placement())
            .expect("the tree reads")
    };
    assert_eq!(at(element(2), None), Some(LogicalPoint::new(50.0, 25.0)));
    // Half outside: the middle of the half that is inside.
    assert_eq!(at(element(3), None), Some(LogicalPoint::new(390.0, 25.0)));
    // A point the caller chose is the point used.
    assert_eq!(
        at(element(2), Some(LogicalPoint::new(12.0, 14.0))),
        Some(LogicalPoint::new(12.0, 14.0))
    );
    // Nowhere to aim.
    assert_eq!(at(element(4), None), None);
    assert_eq!(at(element(5), None), None);
    assert_eq!(at(element(8), None), None);
    assert_eq!(at(element(50), None), None);

    let found = facts(
        &f,
        element(3),
        Some(rect(380.0, 10.0, 60.0, 30.0)),
        &ids(&[3]),
    );
    assert_eq!(found.point, Some(LogicalPoint::new(390.0, 25.0)));
    assert_eq!(
        found.rect,
        Some(rect(380.0, 10.0, 60.0, 30.0)),
        "the bounds as published"
    );
    assert!(found.visible && found.stable && found.enabled && found.receives);
}

#[test]
fn a_hidden_element_is_attached_and_an_absent_one_is_not() {
    let f = window();
    let hidden = facts(&f, element(8), None, &[]);
    assert!(hidden.attached && !hidden.visible);
    let absent = facts(&f, element(50), None, &[]);
    assert!(!absent.attached && !absent.visible && !absent.stable && !absent.enabled);
    assert_eq!(absent.rect, None);
}

#[test]
fn an_element_of_another_window_is_not_attached() {
    let f = window();
    let other = ElementRef::new(
        flui_protocol::tree::WindowId::nth(2).expect("non-zero"),
        element(2).element,
    );
    assert!(!facts(&f, other, None, &ids(&[2])).attached);
}

#[test]
fn the_facts_carry_the_revision_they_were_read_on() {
    let f = window();
    assert_eq!(
        facts(&f, element(2), None, &[]).revision,
        f.owner.revision()
    );
}

/// A handle names the element of its generation: when the slot is reused the
/// old handle is not attached to the new element.
#[test]
fn a_handle_from_before_a_replacement_is_not_attached() {
    let mut f = window();
    let old = element(2);
    assert!(facts(&f, old, None, &[]).attached);

    let replaced = f.id_of(2);
    f.owner.remove(replaced);
    f.add_generation(Some(1), 2, 6, (10.0, 10.0, 80.0, 30.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Plain");
    });
    f.flush();
    assert!(!facts(&f, old, None, &[]).attached, "the old handle");
    let new = element_of(render_id(2, 6));
    assert!(facts(&f, new, None, &[]).attached, "the replacement");
}

/// A scroll view's bounds are its viewport, so a row wholly outside them is
/// off screen, as Flutter marks it `isHidden`. A screen reader reaches the row
/// in view and the first row past the edge (which it moves to in order to
/// scroll it in), not the rows beyond it. An agent reads and finds every row
/// the scroll view keeps, as `flutter_test`'s finders do; the row's
/// actionability says it is not visible.
#[test]
fn a_reader_stops_past_a_scroll_views_edge_and_an_agent_reads_every_row() {
    use accesskit_consumer::common_filter;
    use flui_protocol::{locator::LocateParams, locator::Locator, tree::Place, tree::ReadQuery};

    let f = window();
    let update = f
        .owner
        .to_accesskit_tree_update(None)
        .expect("the tree is assembled");
    let tree = accesskit_consumer::Tree::new(update, true);
    let reader: Vec<String> = tree
        .state()
        .node_by_tree_local_id(
            accesskit::NodeId(element(13).element.as_u64()),
            accesskit::TreeId::ROOT,
        )
        .expect("the scroll view is published")
        .filtered_children(common_filter)
        .filter_map(|row| row.label())
        .collect();
    assert_eq!(reader, ["In view", "Past the edge"]);

    let agent: Vec<Option<String>> = f
        .owner
        .read_wire(&ReadQuery::new().root(element(13).element), placement())
        .expect("the tree reads")
        .nodes
        .roots()
        .flat_map(Place::children)
        .map(|row| row.name.clone())
        .collect();
    assert_eq!(
        agent,
        [
            Some("In view".to_owned()),
            Some("Past the edge".to_owned()),
            Some("Beyond the edge".to_owned()),
        ]
    );
    let found = f
        .owner
        .locate_wire(
            &LocateParams::new(Locator::named("Beyond the edge")),
            placement(),
        )
        .expect("the tree reads")
        .matches;
    assert_eq!(found.len(), 1, "an agent finds every built row");
    assert!(!facts(&f, found[0].element, None, &[]).visible);
}

/// A render object of an owner carries the owner's seal; outside the owner it is named by its
/// slot and count, so a hit path of sealed ids reaches the node it owns (ADR-0565 §4).
#[test]
fn a_pointer_act_reaches_the_node_of_a_sealed_render_object() {
    use flui_foundation::generation::{SealPool, SealedGenSlots};
    use flui_foundation::markers::Render;

    static TABLE: SealPool<Render> = SealPool::new();
    let _other = TABLE.lease().expect("a fresh table has seals");
    let mut ledger = SealedGenSlots::<Render>::on(TABLE.lease().expect("a fresh table has seals"));
    let window_object = ledger.mint_fresh().expect("a fresh slot");
    let button_object = ledger.mint_fresh().expect("a fresh slot");
    assert!(
        button_object.seal().is_some(),
        "an owner's id carries its seal"
    );

    let mut f = Fixture::new();
    f.add_render(None, 1, window_object, (0.0, 0.0, 400.0, 300.0), |c| {
        c.set_label("Mail");
    });
    f.add_render(Some(1), 2, button_object, (10.0, 10.0, 80.0, 30.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Plain");
    });
    f.flush();
    let target = element_of(button_object);
    assert_eq!(
        target,
        element_of(RenderId::fixture(1, button_object.name().count())),
        "the handle carries the name, not the seal"
    );
    let steady = Some(rect(10.0, 10.0, 80.0, 30.0));
    let found = facts(&f, target, steady, &[button_object, window_object]);
    assert!(found.receives, "the pointer reaches the button: {found:?}");
    assert_eq!(found.first_failed(), None, "{found:?}");
}

/// A page of a popup stands past the window, and its own rect, not the window's, is what cuts the
/// buttons on it.
///
/// Red-check: cut what a page holds to the window.
/// ```diff
/// src/agent/actionability.rs
/// -        if is_popup_page(owner, &above) {
/// +        if false {
/// ```
#[test]
fn a_popup_page_past_the_window_shows_what_lies_on_it() {
    let mut f = window();
    let button = |f: &mut Fixture, index, label: &'static str, rect| {
        f.add(Some(20), index, rect, |c| {
            c.set_role(SemanticsRole::Button);
            c.set_label(label);
        });
    };
    f.add(Some(1), 20, (500.0, 60.0, 80.0, 100.0), |c| {
        c.set_label("Menu");
    });
    button(&mut f, 21, "On it", (500.0, 60.0, 80.0, 30.0));
    button(&mut f, 22, "Half on it", (560.0, 60.0, 80.0, 30.0));
    button(&mut f, 23, "Past it", (500.0, 200.0, 80.0, 30.0));
    let menu = f.id_of(20);
    let shown = |f: &Fixture| {
        [20, 21, 22, 23].map(|index| {
            let read = facts(f, element(index), None, &ids(&[index]));
            read.visible.then_some(read.point).flatten()
        })
    };
    f.flush();
    assert_eq!(shown(&f), [None; 4], "a panel like any other");

    let page = f.owner.get_mut(menu).expect("the fixture has the page");
    page.set_popup_page(true);
    f.flush();
    let at = |x, y| Some(LogicalPoint::new(x, y));
    assert_eq!(
        shown(&f),
        [at(540.0, 110.0), at(540.0, 75.0), at(570.0, 75.0), None]
    );
}

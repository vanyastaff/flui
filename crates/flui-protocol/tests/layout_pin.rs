//! Two pins of a window compared: what one edit moved is one line, and nothing that differs is equal.

use flui_protocol::layout::{LayoutPin, LayoutShifts, PinnedElement, ShiftedPlace};
use flui_protocol::tree::{ElementId, Node, Preorder, Rect};
use flui_protocol::wire::Role;

/// An element with a box and what it holds.
fn element(role: Role, name: &str, at: [i32; 4], below: Vec<Preorder<Node>>) -> Preorder<Node> {
    let id = ElementId::nth(1).expect("a handle is no zero");
    let mut node = Node::new(id, role, "");
    node.name = (!name.is_empty()).then(|| name.to_owned());
    let size = |side: i32| u32::try_from(side).expect("a side is no less than 0");
    node.surface_rect = Some(Rect {
        x: at[0],
        y: at[1],
        width: size(at[2]),
        height: size(at[3]),
    });
    Preorder::under(node, below)
}

fn button(name: &str, at: [i32; 4]) -> Preorder<Node> {
    element(Role::Button, name, at, Vec::new())
}

/// A window of 800 × 600 with `below` in it.
fn pin(below: Vec<Preorder<Node>>) -> LayoutPin {
    let window = element(Role::Window, "", [0, 0, 800, 600], below);
    LayoutPin::of(&flui_protocol::tree::Tree::new(window, false)).expect("a whole tree")
}

fn shifts(before: Vec<Preorder<Node>>, after: Vec<Preorder<Node>>) -> LayoutShifts {
    pin(before).shifts_to(&pin(after)).expect("something moved")
}

/// Rows of 40, `gap` apart, in a list that starts at 16 and keeps `inset` around them.
fn list(names: &[&str], inset: i32, gap: i32) -> Preorder<Node> {
    let height = |rows: usize| i32::try_from(rows).expect("few rows") * (40 + gap);
    let rows = names
        .iter()
        .enumerate()
        .map(|(row, name)| button(name, [16 + inset, 16 + inset + height(row), 200, 40]));
    let size = [200 + 2 * inset, height(names.len()) - gap + 2 * inset];
    element(
        Role::List,
        "Account",
        [16, 16, size[0], size[1]],
        rows.collect(),
    )
}

const ROWS: [&str; 5] = ["Name", "Email", "Password", "Language", "Sign out"];

#[test]
fn one_edit_is_one_line_and_how_many_it_moved() {
    let below = |inset, gap| vec![list(&ROWS, inset, gap)];
    let gap = shifts(below(8, 8), below(8, 12));
    assert_eq!(
        gap.to_string(),
        "5 differing elements in a window of 7\n  \
         down from the one above +4 (8 -> 12): button \"Email\", button \"Password\", button \"Language\" \
         and 1 more"
    );
    let inset = shifts(below(8, 8), below(12, 8));
    assert_eq!(
        inset.to_string(),
        "6 differing elements in a window of 7\n  \
         right from the edge around +4 (8 -> 12): button \"Name\", button \"Email\", button \"Password\" \
         and 2 more\n  \
         down from the edge around +4 (8 -> 12): button \"Name\""
    );
}

/// Each case: the two frames, and the lines of the answer after the first.
#[test]
fn what_differs_is_said_by_what_it_is() {
    let cards = |names: &[&str]| {
        let card = |(row, name): (usize, &&str)| {
            let top = 60 * i32::try_from(row).expect("few rows");
            let text = element(Role::Label, name, [8, top + 8, 100, 20], Vec::new());
            element(Role::Group, "", [0, top, 200, 50], vec![text])
        };
        names.iter().enumerate().map(card).collect::<Vec<_>>()
    };
    let row = |second: [i32; 4]| {
        vec![
            button("A", [0, 0, 20, 20]),
            button("B", [30, 0, 20, 20]),
            button("C", second),
        ]
    };
    let named = |name: &str| vec![button("A", [0, 0, 20, 20]), button(name, [30, 0, 20, 20])];
    let resized = |size: i32| {
        let window = element(
            Role::Window,
            "",
            [0, 0, size, 600],
            vec![button("A", [0, 0, 20, 20])],
        );
        LayoutPin::of(&flui_protocol::tree::Tree::new(window, false)).expect("a whole tree")
    };
    let cases = [
        (
            "one drawn over another, as far from its neighbour as before",
            shifts(row([60, 0, 20, 20]), row([30, 0, 20, 20])),
            "right from the one before -30 (10 -> -20): button \"C\"",
        ),
        (
            "another name in the same box",
            shifts(named("Save"), named("Send")),
            "renamed: button \"Save\" -> button \"Send\"",
        ),
        (
            "a row more, and those below it as far apart as before",
            shifts(vec![list(&ROWS[1..], 8, 8)], vec![list(&ROWS, 8, 8)]),
            "appeared: button \"Name\"",
        ),
        (
            "a card more, each known by what is written in it",
            shifts(cards(&ROWS[1..]), cards(&ROWS)),
            "appeared: group",
        ),
        (
            "a row less",
            shifts(
                vec![list(&ROWS, 8, 8)],
                vec![list(&["Name", "Email", "Language", "Sign out"], 8, 8)],
            ),
            "gone: button \"Password\"",
        ),
        (
            "a window of another size",
            resized(800)
                .shifts_to(&resized(760))
                .expect("another width"),
            "width -40 (800 -> 760): window",
        ),
        (
            "a pixel, where nothing moved by more",
            shifts(row([60, 0, 20, 20]), row([61, 0, 20, 20])),
            "right from the one before +1 (10 -> 11): button \"C\"",
        ),
    ];
    for (name, answer, line) in cases {
        let text = answer.to_string();
        let lines: Vec<&str> = text.lines().skip(1).map(str::trim_start).collect();
        assert_eq!(lines, [line], "{name}");
    }

    // The list, the two rows below the one that is gone, and that one.
    let four = ["Name", "Email", "Language", "Sign out"];
    let less = shifts(vec![list(&ROWS, 8, 8)], vec![list(&four, 8, 8)]);
    assert_eq!((less.differing, less.of), (4, 6), "{less}");
}

/// Rounding to whole pixels moves a box by one here and there: counted beside a change that is one.
#[test]
fn a_pixel_beside_a_change_is_counted_as_rounding() {
    let at = |second: i32, third: i32| {
        vec![
            button("A", [0, 0, 20, 20]),
            button("B", [second, 0, 20, 20]),
            button("C", [third, 0, 20, 20]),
        ]
    };
    let answer = shifts(at(30, 60), at(34, 65));
    assert_eq!(
        (answer.shifts.len(), answer.by_one_pixel),
        (1, 1),
        "{answer}"
    );
    assert_eq!(
        (answer.shifts[0].place, answer.shifts[0].by),
        (ShiftedPlace::After, 4)
    );
    assert!(answer.to_string().ends_with("1 other by one pixel"));

    // What holds a box that is a pixel off still has a size of its own.
    let list = |height: i32, row: i32, saved: i32| {
        let rows = vec![button("A", [16, 16, 200, row])];
        vec![
            element(Role::List, "Rows", [16, 16, 200, height], rows),
            button("Save", [saved, 16, 80, 32]),
        ]
    };
    for saved in [300, 340] {
        let answer = shifts(list(200, 30, 300), list(240, 29, saved));
        let text = answer.to_string();
        assert!(
            text.contains("height +40 (200 -> 240): list \"Rows\""),
            "{text}"
        );
        assert!(text.ends_with("1 other by one pixel"), "{text}");
    }
}

/// Whatever box of whatever element differs by whatever, the answer names something.
#[test]
fn no_difference_is_without_a_line() {
    // Those with no height or no width, two of each in one place, are elements as others are.
    let points = [
        [300, 60, 20, 0],
        [300, 60, 20, 0],
        [300, 90, 0, 20],
        [300, 90, 0, 20],
        [300, 60, 0, 0],
    ];
    let points = points.map(|at| button("Point", at));
    let mut shown = vec![list(&ROWS, 8, 8), button("Save", [300, 16, 80, 32])];
    shown.extend(points);
    let base = pin(shown);
    let count = base.elements().len();
    // One box alone, and two by the same amount.
    let changed = (0..count).flat_map(|first| (first..count).map(move |second| [first, second]));
    for [first, second] in changed {
        for side in 0..4 {
            for by in [-1, 1, 7, 90] {
                let mut elements = base.elements().to_vec();
                elements[first].at[side] += by;
                if second != first {
                    elements[second].at[side] += by;
                }
                // A side below nothing is no box.
                let Some(other) = LayoutPin::from_elements(elements) else {
                    assert!(side > 1 && by < 0, "{first} {second} {side} {by}");
                    continue;
                };
                let answer = base.shifts_to(&other).expect("a box differs");
                assert!(
                    !answer.shifts.is_empty(),
                    "{first} {second} {side} {by}: {answer:#?}"
                );
            }
        }
    }
    assert_eq!(base.shifts_to(&base.clone()), None);
}

/// An answer keeps to a few lines however much differs, and unlike siblings past any table are matched
/// in order.
#[test]
fn an_answer_is_short_whatever_the_page() {
    let rows = |shift: i32| {
        (0..2100)
            .map(|row: i32| {
                let name = format!("row {row} of {shift}");
                button(
                    &name,
                    [row % 7 * shift, row * 50 + row % 11 * shift, 100, 40],
                )
            })
            .collect::<Vec<_>>()
    };
    let text = shifts(rows(0), rows(3)).to_string();
    assert!(text.lines().count() <= 19, "{text}");
    assert!(text.len() <= 3000, "{} bytes", text.len());
    assert!(text.contains("and 2092 more renamed"), "{text}");
}

/// A pin is refused where its depths are no tree, and leaves out what has no box but not what is in it.
#[test]
fn a_pin_is_a_tree() {
    let mut boxless = element(
        Role::Group,
        "",
        [0; 4],
        vec![button("In it", [5, 5, 10, 10])],
    );
    for node in boxless.iter_mut() {
        if node.role == Role::Group {
            node.surface_rect = None;
        }
    }
    let kept = pin(vec![boxless]);
    let read: Vec<(usize, Role)> = kept
        .elements()
        .iter()
        .map(|it| (it.depth, it.role))
        .collect();
    assert_eq!(read, [(0, Role::Window), (1, Role::Button)]);
    let elements: Vec<PinnedElement> = kept.elements().to_vec();
    assert_eq!(LayoutPin::from_elements(elements.clone()), Some(kept));
    assert_eq!(LayoutPin::from_elements(Vec::new()), None, "no element");
    let refused = |edit: fn(&mut PinnedElement)| {
        let mut elements = elements.clone();
        edit(&mut elements[1]);
        assert_eq!(LayoutPin::from_elements(elements), None);
    };
    refused(|it| it.depth = 2);
    refused(|it| it.at[0] = i64::MIN);
    refused(|it| it.at[1] = i64::MAX);
    refused(|it| it.at[2] = -1);
    refused(|it| it.at[3] = 1 << 32);

    // A tree whose boxes are on the screen alone has nothing to hold: two of those are not equal.
    let mut window = element(Role::Window, "", [0; 4], Vec::new());
    for node in window.iter_mut() {
        node.rect = node.surface_rect.take();
    }
    assert_eq!(
        LayoutPin::of(&flui_protocol::tree::Tree::new(window, false)),
        None
    );
}

/// A long identifier is told apart by more of it than a line shows, and a line says that it was cut.
#[test]
fn a_long_identifier_is_shown_cut_and_compared_beyond_the_cut() {
    let long = "настройки/account/notifications/by-email/row-";
    let of = |last: char| {
        let mut row = button("Row", [0, 0, 20, 20]);
        for node in row.iter_mut() {
            node.identifier = Some(format!("{long}{last}{}", "x".repeat(1 << 20)));
        }
        pin(vec![row])
    };
    let kept = of('1').elements()[1].identifier.clone();
    assert_eq!(kept.map(|it| it.chars().count()), Some(200));
    let text = of('1')
        .shifts_to(&of('2'))
        .expect("another row")
        .to_string();
    let shown = long.chars().take(40).collect::<String>();
    let shown = format!("[identifier={shown:?}…]");
    assert!(
        text.contains(&format!("appeared: button \"Row\" {shown}")),
        "{text}"
    );
}

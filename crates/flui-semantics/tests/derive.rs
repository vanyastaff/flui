//! A locator derived from an element (ADR-0497), through the public API: which of the element's
//! facts it is written with, and that it finds the element and nothing else.

use flui_foundation::testing::goals::Goals;
use flui_foundation::testing::heap::HeapCounts;
use flui_protocol::{
    locator::LocateParams, locator::Locator, locator::Pick, locator::TextMatch, wire::Role,
};
use flui_semantics::{SemanticsConfiguration, SemanticsRole, WireReadError};
use proptest::prelude::*;

use crate::fixture::{Fixture, element, placement};

type Configure<'c> = &'c dyn Fn(&mut SemanticsConfiguration);

/// A tree written as rows of `(parent, index, configure)`, the root first.
fn tree(rows: &[(u32, u32, Configure<'_>)]) -> Fixture {
    let mut f = Fixture::new();
    for &(parent, index, configure) in rows {
        let parent = (parent != 0).then_some(parent);
        let rect = (f64::from(index) * 10.0, 0.0, 9.0, 9.0);
        f.add(parent, index, rect, configure);
    }
    f.flush();
    f
}

fn labelled(role: SemanticsRole, label: &'static str) -> impl Fn(&mut SemanticsConfiguration) {
    move |c| {
        c.set_role(role);
        c.set_label(label);
    }
}

fn plain(role: SemanticsRole) -> impl Fn(&mut SemanticsConfiguration) {
    move |c| c.set_role(role)
}

fn derived(f: &Fixture, index: u32) -> Locator {
    let derived = f.owner.derive_locator_wire(element(index), placement());
    let derived = derived.unwrap_or_else(|error| panic!("node {index}: {error}"));
    assert_eq!(derived.revision, f.owner.revision());
    derived.locator
}

/// What `locator` finds, by the handles the tree answers with.
fn found(f: &Fixture, locator: &Locator) -> Vec<flui_protocol::tree::ElementRef> {
    let matches = f
        .owner
        .locate_wire(&LocateParams::new(locator.clone()), placement())
        .expect("the fixture tree reads");
    matches.matches.iter().map(|found| found.element).collect()
}

/// Two address books with the same people in both, a toolbar of unnamed buttons, and one of each
/// thing that names itself.
///
/// ```text
///  1 window "Contacts"
///   2 button "Save" #save      3 button "Save as"   4 link "Save"
///   5 text input = "Hello"
///   7 tool bar "Format" → 8 button, 9 button
///  10 list "Home" → 11 list item → 12 text "Alice"   13 button "Delete"
///                   14 list item → 15 text "Bob"     16 button "Delete"
///                   17 list item → 18 text "Carol"   19 button "Delete"
///  20 list "Work" → 21 list item → 22 text "Alice"   23 button "Delete"
///                   24 list item → 25 text "Bob"     26 button "Delete"
///  30 tool bar "View" → 31 button
///  32 button                    33 text "Contacts"
/// ```
fn contacts() -> Fixture {
    use SemanticsRole::{Button, Link, List, ListItem, TextInput, Toolbar};
    let item = plain(ListItem);
    let delete = labelled(Button, "Delete");
    let text = |label: &'static str| move |c: &mut SemanticsConfiguration| c.set_label(label);
    let (alice, bob, carol) = (text("Alice"), text("Bob"), text("Carol"));
    tree(&[
        (0, 1, &text("Contacts")),
        (1, 2, &|c| {
            c.set_role(Button);
            c.set_label("Save");
            c.set_identifier("save");
        }),
        (1, 3, &labelled(Button, "Save as")),
        (1, 4, &labelled(Link, "Save")),
        (1, 5, &|c| {
            c.set_role(TextInput);
            c.set_value("Hello");
            c.set_focused(true);
        }),
        (1, 7, &labelled(Toolbar, "Format")),
        (7, 8, &plain(Button)),
        (7, 9, &plain(Button)),
        (1, 10, &labelled(List, "Home")),
        (10, 11, &item),
        (11, 12, &alice),
        (11, 13, &delete),
        (10, 14, &item),
        (14, 15, &bob),
        (14, 16, &delete),
        (10, 17, &item),
        (17, 18, &carol),
        (17, 19, &delete),
        (1, 20, &labelled(List, "Work")),
        (20, 21, &item),
        (21, 22, &alice),
        (21, 23, &delete),
        (20, 24, &item),
        (24, 25, &bob),
        (24, 26, &delete),
        (1, 30, &labelled(Toolbar, "View")),
        (30, 31, &plain(Button)),
        (1, 32, &plain(Button)),
        (1, 33, &text("Contacts")),
    ])
}

/// One element per row: the locator is written with the first fact that tells it from the rest.
#[test]
fn an_element_is_named_by_the_first_fact_that_is_its_own() {
    let f = contacts();
    let home = || Locator::role(Role::List).name("Home");
    let work = || Locator::role(Role::List).name("Work");
    let item =
        |name: &str| Locator::role(Role::ListItem).has(Locator::role(Role::Label).name(name));
    let delete = || Locator::role(Role::Button).name("Delete");
    let table = [
        (1, Locator::root()),
        (2, Locator::identifier("save")),
        (3, Locator::role(Role::Button).name("Save as")),
        (4, Locator::role(Role::Link).name("Save")),
        // What the field holds is what the test changes.
        (5, Locator::role(Role::TextInput)),
        (10, home()),
        // Nothing of its own: the text in it names it.
        (17, item("Carol")),
        (19, delete().within(item("Carol"))),
        // Alice is in both lists, so the list is in it too.
        (21, item("Alice").within(work())),
        (23, delete().within(item("Alice").within(work()))),
        (16, delete().within(item("Bob").within(home()))),
        // The button after the tool bar is not in it.
        (
            31,
            Locator::role(Role::Button).within(Locator::role(Role::Toolbar).name("View")),
        ),
        // The window is called so too.
        (
            33,
            Locator::role(Role::Label)
                .name("Contacts")
                .within(Locator::root()),
        ),
        // Nothing the tree says tells the two apart.
        (
            9,
            Locator::role(Role::Button)
                .within(Locator::role(Role::Toolbar).name("Format"))
                .pick(Pick::Nth(1)),
        ),
    ];
    for (index, expected) in table {
        let locator = derived(&f, index);
        assert_eq!(locator, expected, "node {index}");
        assert_eq!(found(&f, &locator), [element(index)], "node {index}");
    }
}

/// An identifier needs to be unique only among siblings (ADR-0240 §4): the scope says which.
#[test]
fn an_identifier_used_twice_is_named_with_its_scope() {
    let delete = |c: &mut SemanticsConfiguration| {
        c.set_role(SemanticsRole::Button);
        c.set_identifier("delete");
    };
    let f = tree(&[
        (0, 1, &|_| {}),
        (1, 2, &labelled(SemanticsRole::List, "Inbox")),
        (2, 3, &delete),
        (1, 4, &labelled(SemanticsRole::List, "Archive")),
        (4, 5, &delete),
    ]);
    let archive = Locator::role(Role::List).name("Archive");
    assert_eq!(
        derived(&f, 5),
        Locator::identifier("delete").within(archive)
    );
}

/// A role ARIA forbids a name carries its text as its description.
#[test]
fn an_element_with_no_name_is_named_by_its_description() {
    let hinted = |hint: &'static str| {
        move |c: &mut SemanticsConfiguration| {
            c.set_role(SemanticsRole::Button);
            c.set_hint(hint);
        }
    };
    let f = tree(&[
        (0, 1, &|_| {}),
        (1, 2, &hinted("Closes the window")),
        (1, 3, &hinted("Opens a file")),
    ]);
    assert_eq!(
        derived(&f, 3),
        Locator::role(Role::Button).description(TextMatch::exact("Opens a file"))
    );
}

/// A locator has at most three scopes, one inside another: past them it says less than the element's
/// place in the third.
#[test]
fn an_element_is_scoped_three_deep_and_no_deeper() {
    // Each list holds a list "left" and a list "right" of the next level, down to one "Go" in each
    // of the last.
    let nested = |levels: usize| {
        let names = [
            ["1 left", "1 right"],
            ["2 left", "2 right"],
            ["3 left", "3 right"],
            ["4 left", "4 right"],
        ];
        let mut f = Fixture::new();
        let rect = (0.0, 0.0, 9.0, 9.0);
        f.add(None, 1, rect, |_| {});
        let (mut parents, mut next) = (vec![1], 2);
        for sides in &names[..levels] {
            let mut lists = Vec::new();
            for &parent in &parents {
                for side in sides {
                    f.add(
                        Some(parent),
                        next,
                        rect,
                        labelled(SemanticsRole::List, side),
                    );
                    lists.push(next);
                    next += 1;
                }
            }
            parents = lists;
        }
        for &parent in &parents {
            f.add(
                Some(parent),
                next,
                rect,
                labelled(SemanticsRole::Button, "Go"),
            );
            next += 1;
        }
        f.flush();
        (f, next - 1)
    };
    let go = || Locator::role(Role::Button).name("Go");
    let right = |level: &str| Locator::role(Role::List).name(format!("{level} right"));
    let third = || right("3").within(right("2").within(right("1")));

    let (f, last) = nested(3);
    assert_eq!(derived(&f, last), go().within(third()));

    let (f, last) = nested(4);
    let locator = derived(&f, last);
    assert_eq!(locator, go().within(third()).pick(Pick::Nth(1)));
    assert_eq!(found(&f, &locator), [element(last)]);
}

/// Two copies of one deep panel: each list in them is told from the rest only by the lists it is in, so
/// every chain of three scopes is tried, and none of them twice.
#[test]
fn the_search_for_scopes_grows_with_the_square_of_the_depth() {
    let searched = |depth: u32| {
        let mut f = Fixture::new();
        let rect = (0.0, 0.0, 9.0, 9.0);
        f.add(None, 1, rect, |_| {});
        for copy in [0, 1] {
            let mut parent = 1;
            for level in 0..depth {
                let list = 2 + copy * depth + level;
                f.add(Some(parent), list, rect, |c| {
                    c.set_role(SemanticsRole::List);
                    c.set_label(format!("Level {level}"));
                });
                parent = list;
            }
        }
        f.flush();
        let last = element(1 + 2 * depth);
        // Builds the tree the reads share.
        assert!(found(&f, &Locator::default()).contains(&last));
        let (counts, derived) =
            HeapCounts::during(|| f.owner.derive_locator_wire(last, placement()));
        let locator = derived.expect("the tree shows it").locator;
        let level = Locator::role(Role::List).name(format!("Level {}", depth - 1));
        assert_eq!(locator, level.pick(Pick::Nth(1)));
        counts.allocations
    };
    let (shallow, deep) = (searched(20), searched(40));
    assert!(
        deep <= 4 * shallow,
        "twice as deep: {shallow} allocations and then {deep}"
    );
}

/// A text under an element names it when it is a label, and among the first of them.
#[test]
fn a_paragraph_and_a_late_text_name_nothing() {
    let items = |texts: usize, own: &str| {
        let mut f = Fixture::new();
        let rect = (0.0, 0.0, 9.0, 9.0);
        f.add(None, 1, rect, |_| {});
        f.add(Some(1), 2, rect, plain(SemanticsRole::ListItem));
        f.add(Some(1), 3, rect, plain(SemanticsRole::ListItem));
        for text in 0..texts {
            let index = 4 + u32::try_from(text).expect("a few texts");
            let label = if text + 1 == texts { own } else { "Text" };
            f.add(Some(2), index, rect, |c| c.set_label(label));
        }
        f.add(Some(3), 200, rect, |c| c.set_label("Text"));
        f.flush();
        f
    };
    let item = || Locator::role(Role::ListItem);
    let by_text = |text: &str| item().has(Locator::role(Role::Label).name(text));
    let by_place = || item().pick(Pick::Nth(0));
    let (label, paragraph) = ("a".repeat(80), "a".repeat(81));
    assert_eq!(derived(&items(1, &label), 2), by_text(&label));
    assert_eq!(derived(&items(1, &paragraph), 2), by_place());
    assert_eq!(derived(&items(64, "Own"), 2), by_text("Own"));
    assert_eq!(derived(&items(65, "Own"), 2), by_place());
}

/// An unnamed container is shown to an agent only while it holds the focus, so a locator scoped by
/// it finds nothing once the focus has moved.
#[test]
fn a_container_shown_only_for_its_focus_scopes_nothing() {
    let rows = |focused: bool| {
        tree(&[
            (0, 1, &|_| {}),
            (1, 2, &move |c| {
                c.set_identifier("left");
                c.set_focused(focused);
            }),
            (2, 3, &labelled(SemanticsRole::Button, "Go")),
            (1, 4, &labelled(SemanticsRole::Button, "Go")),
        ])
    };
    let locator = derived(&rows(true), 3);
    assert_eq!(
        locator,
        Locator::role(Role::Button).name("Go").pick(Pick::Nth(0))
    );
    assert_eq!(found(&rows(false), &locator), [element(3)]);
}

/// A hidden text is shown only while it holds the focus, so it names nothing.
#[test]
fn a_text_shown_only_for_the_focus_names_nothing() {
    let rows = |focused: bool| {
        tree(&[
            (0, 1, &|_| {}),
            (1, 2, &plain(SemanticsRole::ListItem)),
            (2, 3, &move |c| {
                c.set_hidden(true);
                c.set_focused(focused);
                c.set_label("Draft");
            }),
            (1, 5, &plain(SemanticsRole::ListItem)),
        ])
    };
    let draft = Locator::named("Draft");
    assert_eq!(found(&rows(true), &draft), [element(3)]);
    assert_eq!(found(&rows(false), &draft), []);
    let locator = derived(&rows(true), 2);
    assert_eq!(locator, Locator::role(Role::ListItem).pick(Pick::Nth(0)));
    assert_eq!(found(&rows(false), &locator), [element(2)]);
}

#[test]
fn an_element_the_tree_does_not_show_has_no_locator() {
    let f = contacts();
    let missing = element(99);
    assert_eq!(
        f.owner.derive_locator_wire(missing, placement()),
        Err(WireReadError::NotFound {
            element: missing.element
        })
    );
    assert_eq!(
        Fixture::new()
            .owner
            .derive_locator_wire(missing, placement()),
        Err(WireReadError::NoTree)
    );
}

/// One node of a generated tree: under which earlier node, and what it says of itself. Few labels
/// and roles, so most nodes are like others.
#[derive(Debug, Clone)]
struct Row {
    parent: prop::sample::Index,
    role: SemanticsRole,
    label: Option<&'static str>,
    hint: Option<&'static str>,
    identifier: Option<&'static str>,
}

fn row() -> impl Strategy<Value = Row> {
    let role = prop::sample::select(vec![
        SemanticsRole::None,
        SemanticsRole::Button,
        SemanticsRole::ListItem,
        SemanticsRole::List,
    ]);
    let text = || prop::option::weighted(0.5, prop::sample::select(vec!["a", "b", "c"]));
    let rare = || prop::option::weighted(0.1, prop::sample::select(vec!["x", "y"]));
    (any::<prop::sample::Index>(), role, text(), rare(), rare()).prop_map(
        |(parent, role, label, hint, identifier)| Row {
            parent,
            role,
            label,
            hint,
            identifier,
        },
    )
}

/// Whatever the tree, the locator derived for each element of it finds that element alone, and
/// only one that needs its place among others like it picks by place.
#[test]
fn a_derived_locator_finds_its_element_and_no_other() {
    let goals = Goals::new();
    let by_place = goals.must("an element was picked by its place among others");
    let by_words = goals.must("an element was picked by what it says");
    proptest!(ProptestConfig::with_cases(512), |(
        rows in prop::collection::vec(row(), 0..40),
        focused in any::<prop::sample::Index>(),
    )| {
        let count = rows.len();
        let focused = focused.index(count + 1);
        let mut f = Fixture::new();
        f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |_| {});
        for (at, row) in rows.into_iter().enumerate() {
            let index = u32::try_from(at + 2).expect("a small tree");
            let parent = u32::try_from(row.parent.index(at + 1) + 1).expect("a small tree");
            f.add(Some(parent), index, (0.0, 0.0, 9.0, 9.0), |c| {
                c.set_role(row.role);
                if let Some(label) = row.label { c.set_label(label); }
                if let Some(hint) = row.hint { c.set_hint(hint); }
                if let Some(identifier) = row.identifier { c.set_identifier(identifier); }
                c.set_focused(at == focused);
            });
        }
        f.flush();
        for shown in found(&f, &Locator::default()) {
            let locator = f.owner.derive_locator_wire(shown, placement());
            let locator = locator.expect("the tree shows it").locator;
            by_place.reach_if(locator.pick != Pick::default());
            by_words.reach_if(locator.pick == Pick::default() && !locator.root);
            prop_assert_eq!(found(&f, &locator), [shown], "{:?}", locator);
        }
    });
}

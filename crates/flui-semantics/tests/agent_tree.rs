//! The tree an agent reads is kept between its reads and follows each publication: it reads as one
//! built anew does, and bringing it up to date costs what the frame changed.

use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, Offset};
use flui_foundation::testing::heap::HeapCounts;
use flui_protocol::locator::{LocateParams, Locator};
use flui_protocol::tree::{ReadQuery, Tree};
use flui_protocol::wait::{Condition, Expectation};
use flui_protocol::wire::Role;
use flui_semantics::{
    Announcements, EventSet, InputCounts, Placement, SemanticsIdentitySource, SemanticsRole,
    Toggled, Urgency, WaitFacts, Watch, WireLocateError, WireReadError,
};

use crate::fixture::{Fixture, element, placement, window};

const NO_FACTS: WaitFacts = WaitFacts {
    frames: 0,
    settled: false,
    events: EventSet::EMPTY,
    input: InputCounts::NONE,
    dialog: false,
};

/// The tree as an agent reads it. Its revision is taken off: it counts what the window published, so two
/// windows that show the same may differ in it, and one tree read as another only by it did not change.
fn read(f: &Fixture) -> Result<Tree, WireReadError> {
    let mut tree = f.owner.read_wire(&ReadQuery::default(), placement())?;
    assert_eq!(tree.revision.take(), Some(f.owner.revision()));
    Ok(tree)
}

/// A window of `rows` rows, each a container over a named button and a text, numbered from 2.
fn rows(rows: u32) -> Fixture {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("App"));
    for row in 0..rows {
        let row = 2 + row * 3;
        f.add(Some(1), row, (0.0, 0.0, 400.0, 20.0), |_| {});
        f.add(Some(row), row + 1, (0.0, 0.0, 50.0, 20.0), |c| {
            c.set_role(SemanticsRole::Button);
            c.set_label(format!("Open {row}"));
            c.set_identifier(format!("open-{row}"));
        });
        f.add(Some(row), row + 2, (60.0, 0.0, 50.0, 20.0), |c| {
            c.set_label(format!("Row {row}"));
        });
    }
    f.flush();
    f
}

/// One frame's change to a window, and how many nodes the adapter is handed for it.
struct Step {
    what: &'static str,
    change: fn(&mut Fixture),
    handed: Handed,
}

#[derive(Debug, PartialEq, Eq)]
enum Handed {
    /// These many, applied to the tree the reads keep: none where only the focus moved.
    Changed(usize),
    /// Every one: the reads build theirs again.
    Whole,
}

const fn step(what: &'static str, handed: Handed, change: fn(&mut Fixture)) -> Step {
    Step {
        what,
        change,
        handed,
    }
}

/// The ways a frame changes the nodes of a tree, their places, order and focus, told change by change
/// until a frame tells the whole.
const STEPS: [Step; 15] = [
    step("a name", Handed::Changed(1), |f| {
        f.rebuild(4, &[], |c| c.set_label("Renamed"));
    }),
    step("a state", Handed::Changed(1), |f| {
        f.rebuild(3, &[], |c| {
            c.set_toggled(Some(Toggled::On));
            c.set_enabled(Some(false));
        });
    }),
    step("a place", Handed::Changed(1), |f| {
        let row = f.id_of(2);
        f.owner.tree_mut().set_origin(row, Offset::new(0.0, 40.0));
    }),
    step("a new row", Handed::Changed(2), |f| {
        f.add(Some(1), 40, (0.0, 90.0, 50.0, 20.0), |c| {
            c.set_role(SemanticsRole::Link);
            c.set_label("New");
        });
    }),
    step("another order", Handed::Changed(1), |f| {
        f.rebuild(1, &[40, 11, 8, 5, 2], |_| {});
    }),
    step("a text in another row", Handed::Changed(2), |f| {
        f.rebuild(5, &[6], |_| {});
        f.rebuild(2, &[3, 4, 7], |_| {});
    }),
    step("a group put between", Handed::Changed(2), |f| {
        f.rebuild(2, &[], |_| {});
        f.add(Some(2), 41, (0.0, 0.0, 120.0, 20.0), |c| {
            c.set_role(SemanticsRole::Group);
            c.set_label("Between");
        });
        f.rebuild(41, &[3, 4, 7], |_| {});
    }),
    step("a removed subtree", Handed::Changed(1), |f| {
        let id = f.id_of(5);
        f.owner.remove(id);
    }),
    step("an identity that comes back", Handed::Changed(3), |f| {
        f.add(Some(1), 5, (0.0, 60.0, 400.0, 20.0), |_| {});
        f.add(Some(5), 6, (0.0, 0.0, 50.0, 20.0), |c| c.set_label("Back"));
    }),
    step("a hidden row", Handed::Changed(1), |f| {
        f.rebuild(8, &[9, 10], |c| c.set_hidden(true));
    }),
    step("the focus", Handed::Changed(0), |f| {
        f.rebuild(3, &[], |c| c.set_focused(true));
    }),
    step("the focus on the window itself", Handed::Changed(0), |f| {
        f.rebuild(3, &[], |c| c.set_focused(false));
        f.rebuild(1, &[40, 11, 8, 2, 5], |c| c.set_focused(true));
    }),
    step("the focus on nothing", Handed::Changed(0), |f| {
        f.rebuild(1, &[40, 11, 8, 2, 5], |c| c.set_focused(false));
    }),
    step("another root", Handed::Whole, |f| {
        let row = f.id_of(2);
        f.owner.set_root(Some(row));
    }),
    step("a change by hand after it", Handed::Changed(1), |f| {
        change(f, 4, |node| node.config_mut().set_label("By hand"));
    }),
];

/// Changes node `index` through a borrow of it, which tells the tree nothing of its edges.
fn change(f: &mut Fixture, index: u32, with: impl FnOnce(&mut flui_semantics::SemanticsNode)) {
    let id = f.id_of(index);
    with(f.owner.get_mut(id).expect("the node is in the tree"));
    f.owner.mark_dirty(id);
}

/// How many elements named `name` the tree shows.
fn named(f: &Fixture, name: &str) -> usize {
    let params = LocateParams::new(Locator::named(name));
    let found = f.owner.locate_wire(&params, placement());
    found.expect("the tree reads").matches.len()
}

/// Two windows are changed alike. One is read after every frame, the other is handed to its adapter
/// whole before each read, which builds its tree anew: they read alike.
#[test]
fn a_kept_tree_reads_as_one_built_anew() {
    let mut kept = rows(4);
    let mut anew = rows(4);
    let mut last = read(&kept).expect("a flushed tree reads");
    for Step {
        what,
        change,
        handed,
    } in STEPS
    {
        change(&mut kept);
        change(&mut anew);
        let delivered = kept.owner.flush();
        let all = kept.owner.to_accesskit_tree_update(None);
        let all = all.expect("the tree has a root").nodes.len();
        let told = if delivered == all {
            Handed::Whole
        } else {
            Handed::Changed(delivered)
        };
        assert_eq!(told, handed, "{what}: {delivered} of {all}");
        anew.owner.schedule_full_publish();
        anew.flush();
        let now = read(&kept).expect("the kept tree reads");
        assert_eq!(Ok(&now), read(&anew).as_ref(), "after {what}");
        assert_ne!(now, last, "{what} shows");
        last = now;
    }
    // The scale is the adapter's: an agent reads logical pixels at any.
    for f in [&mut kept, &mut anew] {
        f.owner.set_device_pixel_ratio(2.0);
        f.flush();
        assert_eq!(read(f).as_ref(), Ok(&last));
    }
}

/// A change the adapter was not handed yet is read all the same, and reading it leaves the tree
/// that follows the publications as it was.
#[test]
fn a_change_that_waits_for_a_flush_is_read() {
    let mut f = rows(2);
    assert_eq!(named(&f, "Row 2"), 1);
    change(&mut f, 4, |node| node.config_mut().set_label("Renamed"));
    assert_eq!(
        (named(&f, "Row 2"), named(&f, "Renamed")),
        (0, 1),
        "before the flush"
    );
    f.flush();
    assert_eq!(
        (named(&f, "Row 2"), named(&f, "Renamed")),
        (0, 1),
        "after it"
    );
}

/// Another adapter is handed the tree of now, a change that waited for a flush with it: the next
/// read finds that one, not the tree kept of the last publication.
#[test]
fn the_tree_another_adapter_is_handed_is_read() {
    let mut f = rows(2);
    assert_eq!(named(&f, "Row 2"), 1);
    change(&mut f, 4, |node| node.config_mut().set_label("Renamed"));
    f.owner.set_callback(std::rc::Rc::new(|_| {}));
    assert_eq!((named(&f, "Row 2"), named(&f, "Renamed")), (0, 1));
}

/// A watch answers as one made for the turn does, after a frame that changed what it names, one
/// that changed nothing it names, and one the adapter was handed nothing of.
#[test]
fn a_watch_follows_the_frames() {
    let mut f = rows(2);
    let link = f.add_wrapped_region(1, 1, &[(10.0, 40.0, 20.0, 10.0)], |c| {
        c.set_role(SemanticsRole::Link);
        c.set_label("Terms");
    });
    f.flush();
    let conditions = [
        Condition::Appears(Locator::named("Done")),
        Condition::Gone(Locator::named("Row 2")),
        Condition::Matches {
            locator: Locator::role(Role::Button),
            expect: Expectation::Count(3),
        },
        Condition::Matches {
            locator: Locator::role(Role::Link),
            expect: Expectation::Visible,
        },
    ];
    let mut watches = conditions.clone().map(Watch::new);
    let mut asked = |f: &Fixture| {
        let mut holds = [false; 4];
        for ((holds, watch), condition) in holds.iter_mut().zip(&mut watches).zip(&conditions) {
            let now = watch.holds(Some(&f.owner), NO_FACTS, placement());
            let mut fresh = Watch::new(condition.clone());
            assert_eq!(
                now,
                fresh.holds(Some(&f.owner), NO_FACTS, placement()),
                "{condition:?}"
            );
            assert_eq!(watch.observed(), fresh.observed(), "{condition:?}");
            *holds = now;
        }
        holds
    };
    assert_eq!(asked(&f), [false, false, false, true]);
    assert_eq!(
        asked(&f),
        [false, false, false, true],
        "a turn with no frame"
    );
    change(&mut f, 4, |node| node.config_mut().set_label("Done"));
    f.flush();
    assert_eq!(asked(&f), [true, true, false, true]);
    f.add(Some(1), 30, (0.0, 0.0, 10.0, 10.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Third");
    });
    f.flush();
    assert_eq!(asked(&f), [true, true, true, true]);

    // The link's box is the same, and no pointer reaches it any more.
    let revision = f.owner.revision();
    f.unreach(link);
    assert_eq!(f.owner.flush(), 0, "the adapter hears nothing of it");
    assert_eq!(f.owner.revision(), revision);
    assert_eq!(asked(&f), [true, true, true, false]);

    let mut gone = Watch::new(Condition::Gone(Locator::named("Row 2")));
    assert!(gone.holds(Some(&f.owner), NO_FACTS, placement()));
    assert!(
        !gone.holds(None, NO_FACTS, placement()),
        "a window whose tree went shows that nothing is gone"
    );
}

/// A window with no tree yet says so at every read, and a wait parked on it keeps waiting.
#[test]
fn a_window_with_no_tree_says_so_at_every_read() {
    let empty = Fixture::new();
    let mut watch = Watch::new(Condition::Appears(Locator::named("Done")));
    let params = LocateParams::new(Locator::named("Done"));
    for _ in 0..2 {
        assert_eq!(
            empty.owner.locate_wire(&params, placement()),
            Err(WireLocateError::NoTree)
        );
        assert!(!watch.holds(Some(&empty.owner), NO_FACTS, placement()));
        assert!(!watch.is_malformed(), "a tree that has yet to come");
    }
}

/// Two nodes published under one identity break AccessKit's contract: every read says so, none
/// unwinds, and no broken tree is kept for the frame that mends it. A wait takes nothing from such
/// a tree, not that an element is gone, and holds once a frame mends it.
#[test]
fn a_tree_that_breaks_the_contract_is_malformed_until_a_frame_mends_it() {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("App"));
    f.add(Some(1), 2, (0.0, 0.0, 50.0, 20.0), |c| c.set_label("Kept"));
    f.flush();
    read(&f).expect("a flushed tree reads");
    f.add(Some(1), 2, (60.0, 0.0, 50.0, 20.0), |c| c.set_label("Twin"));
    f.flush();
    let params = LocateParams::new(Locator::named("Kept"));
    let mut gone = Watch::new(Condition::Gone(Locator::named("Twin")));
    for _ in 0..2 {
        assert_eq!(read(&f), Err(WireReadError::Malformed));
        assert_eq!(
            f.owner.locate_wire(&params, placement()),
            Err(WireLocateError::Malformed)
        );
        assert!(!gone.holds(Some(&f.owner), NO_FACTS, placement()));
        assert!(gone.is_malformed());
    }
    let twin = f.id_of(2);
    f.owner.remove(twin);
    f.flush();
    let mended = read(&f).expect("one node for each identity reads");
    let app = mended.nodes.first().expect("the application");
    assert_eq!(app.children().count(), 1);
    assert!(gone.holds(Some(&f.owner), NO_FACTS, placement()));
    assert!(!gone.is_malformed());
}

/// A window moved to a display of another scale shows its elements at other pixels: a watch reads
/// them again, though nothing was published.
#[test]
fn a_watch_reads_again_at_another_scale() {
    let f = rows(1);
    let mut watch = Watch::new(Condition::Appears(Locator::identifier("open-2")));
    let mut width = |placement| {
        assert!(watch.holds(Some(&f.owner), NO_FACTS, placement));
        let observed = watch.observed();
        let rect = observed.matched[0].surface_rect.as_ref();
        rect.expect("a button has bounds").width
    };
    assert_eq!(width(placement()), 50);
    let doubled = DevicePixelRatio::try_new(2.0).expect("2 is a ratio");
    assert_eq!(width(Placement::new(doubled, window())), 100);
}

/// What a wait after a frame asks of the heap for a window of a hundred times the elements is what
/// it asks for a small one, but for the list of the elements its walk passed: it copies the nodes
/// the frame changed and no other.
#[test]
fn a_parked_wait_copies_the_nodes_a_frame_changed() {
    let costs = |count: u32| {
        let mut f = rows(count);
        let mut watch = Watch::new(Condition::Appears(Locator::identifier("done")));
        let mut turn = |f: &Fixture| {
            let (counts, holds) =
                HeapCounts::during(|| watch.holds(Some(&f.owner), NO_FACTS, placement()));
            assert!(!holds);
            counts
        };
        turn(&f);
        let mut frame = |name: &str| {
            change(&mut f, 4, |node| node.config_mut().set_label(name));
            let (flush, delivered) = HeapCounts::during(|| f.owner.flush());
            assert_eq!(delivered, 1);
            let read = turn(&f);
            assert_eq!(
                turn(&f),
                HeapCounts::default(),
                "a turn that changed nothing"
            );
            (flush, read)
        };
        frame("One");
        frame("Two")
    };
    let (small_flush, small) = costs(30);
    let (large_flush, large) = costs(3000);
    assert!(
        large_flush.allocations <= small_flush.allocations + 8,
        "a flush copies what changed: {small_flush:?} {large_flush:?}"
    );
    assert!(
        large.allocations <= small.allocations + 16,
        "a read copies no node: {small:?} {large:?}"
    );
}

/// A change that waits for a flush no frame comes for is read once, not at every turn.
#[test]
fn a_watch_reads_a_waiting_change_once() {
    let mut f = rows(30);
    let mut watch = Watch::new(Condition::Appears(Locator::named("Done")));
    let mut turn =
        |f: &Fixture| HeapCounts::during(|| watch.holds(Some(&f.owner), NO_FACTS, placement()));
    turn(&f);
    for (name, done) in [("Soon", false), ("Done", true)] {
        change(&mut f, 4, |node| node.config_mut().set_label(name));
        assert!(f.owner.needs_flush());
        assert_eq!(turn(&f).1, done, "{name}");
        assert_eq!(turn(&f), (HeapCounts::default(), done), "{name}, again");
    }
}

/// All that a turn looks for in one state of the window reads one tree, also where no flush has
/// delivered that state and where the tree breaks the contract: the second wait builds none.
#[test]
fn the_waits_of_one_turn_share_a_tree_no_flush_delivered() {
    let look = |f: &Fixture| {
        let mut watch = Watch::new(Condition::Appears(Locator::named("Done")));
        let (counts, holds) =
            HeapCounts::during(|| watch.holds(Some(&f.owner), NO_FACTS, placement()));
        assert!(!holds);
        (counts.allocations, watch.is_malformed())
    };
    let mut waiting = rows(30);
    waiting.owner.set_device_pixel_ratio(2.0);
    assert!(waiting.owner.needs_flush());
    let mut broken = rows(30);
    broken.add(Some(1), 3, (0.0, 0.0, 9.0, 9.0), |c| c.set_label("Twin"));
    broken.flush();
    for (f, malformed, tree) in [(&waiting, false, 91), (&broken, true, 10)] {
        let (first, second) = (look(f), look(f));
        assert_eq!((first.1, second.1), (malformed, malformed));
        assert!(
            second.0 + tree < first.0,
            "the tree was built again: {first:?} {second:?}"
        );
    }
}

/// A message that waits to be announced changes nothing an agent reads: its reads go on with the
/// tree of the last publication.
#[test]
fn a_waiting_announcement_builds_no_tree() {
    let mut f = rows(30);
    let ids = SemanticsIdentitySource::default()
        .allocate(1000)
        .expect("a fresh source has identities");
    let announcements = Announcements::new(ids[998], ids[999]);
    f.owner.set_announcements(announcements.clone());
    f.flush();
    let first = read(&f).expect("a flushed tree reads");
    let (before, again) = HeapCounts::during(|| read(&f));
    assert_eq!(again.as_ref(), Ok(&first));
    announcements.set_listening(true);
    announcements
        .announcer(Arc::new(|| {}))
        .announce("Saved", Urgency::Polite)
        .expect("the queue has room");
    assert!(f.owner.needs_flush());
    let (waiting, now) = HeapCounts::during(|| read(&f));
    assert_eq!(now, Ok(first));
    assert_eq!(waiting.allocations, before.allocations);
}

/// A window an agent stopped reading keeps its tree for one publication and drops it at the next:
/// from then on a publication costs what it costs where nothing ever read.
#[test]
fn a_window_nobody_reads_drops_its_tree() {
    let mut never = rows(30);
    let mut once = rows(30);
    read(&once).expect("a flushed tree reads");
    let publish = |f: &mut Fixture, name: &str| {
        change(f, 4, |node| node.config_mut().set_label(name));
        HeapCounts::during(|| f.owner.flush()).0
    };
    for name in ["One", "Two"] {
        publish(&mut never, name);
        publish(&mut once, name);
    }
    assert_eq!(publish(&mut once, "Six"), publish(&mut never, "Six"));
}

/// The tree kept for an agent that left goes when asked, in a window that publishes nothing more.
#[test]
fn a_released_tree_is_freed_and_built_again_by_the_next_read() {
    let f = rows(30);
    let first = read(&f).expect("a flushed tree reads");
    let (released, ()) = HeapCounts::during(|| f.owner.release_agent_tree());
    let freed = 0_u64.wrapping_sub(released.live_bytes);
    assert!(
        (91 * 64..1 << 20).contains(&freed),
        "the copy of 91 nodes goes: {freed} bytes"
    );
    assert_eq!(
        HeapCounts::during(|| f.owner.release_agent_tree()).0,
        HeapCounts::default()
    );
    assert_eq!(read(&f), Ok(first));
}

/// A tree read while a change waited for its flush goes with that flush, whether it hands the
/// adapter the change or finds it undone: an idle window keeps one copy.
#[test]
fn a_flush_leaves_one_copy() {
    let freed = |f: &Fixture| {
        let (released, ()) = HeapCounts::during(|| f.owner.release_agent_tree());
        0_u64.wrapping_sub(released.live_bytes)
    };
    let copy = {
        let f = rows(30);
        read(&f).expect("a flushed tree reads");
        freed(&f)
    };
    for (last, handed) in [("Renamed", 1), ("Row 2", 0)] {
        let mut f = rows(30);
        read(&f).expect("a flushed tree reads");
        for name in ["Renamed", last] {
            change(&mut f, 4, |node| node.config_mut().set_label(name));
            read(&f).expect("a waiting change reads");
        }
        assert_eq!(f.owner.flush(), handed);
        let kept = freed(&f);
        assert!(kept < copy * 3 / 2, "{kept} bytes, one copy is {copy}");
    }
}

/// The kept tree still finds what a frame before it moved: a handle an act holds is looked up in
/// the tree of now.
#[test]
fn a_handle_is_found_where_the_last_frame_left_it() {
    let mut f = rows(2);
    let button = element(3);
    let left = |f: &Fixture| {
        let reading = f
            .owner
            .actionability_wire(button, None, None, &[], placement())
            .expect("the tree reads");
        reading.facts.rect.map(|rect| rect.x)
    };
    assert_eq!(left(&f), Some(0.0));
    change(&mut f, 3, |node| {
        node.set_rect(flui_foundation::geometry::Rect::from_ltwh(
            120.0, 0.0, 50.0, 20.0,
        ));
    });
    f.flush();
    assert_eq!(left(&f), Some(120.0));
    let id = f.id_of(2);
    f.owner.remove(id);
    f.flush();
    assert_eq!(left(&f), None, "it left with its row");
}

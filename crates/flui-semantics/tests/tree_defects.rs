//! What is wrong with a semantics tree is kept by the edit that is refused or queued by the
//! publication that finds it, and answered by a read; none of them logs it: all run with the pipeline
//! borrowed, and a `tracing` subscriber is code FLUI does not own.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_protocol::tree::ReadQuery;
use flui_semantics::{
    AccessibilityNodeId, RefusedEdit, SemanticsAction, SemanticsActionHandler,
    SemanticsConfiguration, SemanticsDiagnostic, SemanticsNode, TreeDefect, TreeUpdate,
    WireReadError,
};

use crate::fixture::{Fixture, placement, render_id};

/// Counts the events raised while it is the thread's subscriber.
struct Events(Arc<AtomicUsize>);

impl tracing::Subscriber for Events {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The events `run` raises on this thread, and what it answers.
fn events_of<R>(run: impl FnOnce() -> R) -> (usize, R) {
    let events = Arc::new(AtomicUsize::new(0));
    // A second dispatcher keeps the callsites' interest from being cached against another thread's
    // empty default, which would hide an event from the count.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let answer = tracing::subscriber::with_default(Events(Arc::clone(&events)), || {
        tracing::callsite::rebuild_interest_cache();
        run()
    });
    tracing::callsite::rebuild_interest_cache();
    (events.load(Ordering::Relaxed), answer)
}

/// A root over two groups, each with one named child.
fn sound() -> Fixture {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("App"));
    for group in [2, 3] {
        f.add(Some(1), group, (0.0, 0.0, 200.0, 20.0), |_| {});
        f.add(Some(group), group + 2, (0.0, 0.0, 50.0, 20.0), |c| {
            c.set_label("Item");
        });
    }
    f
}

/// Something wrong with a tree.
struct Case {
    what: &'static str,
    /// Breaks the tree [`sound`] builds.
    break_it: fn(&mut Fixture),
    finding: SemanticsDiagnostic,
    /// What an agent's read answers of the broken tree.
    read: Result<(), WireReadError>,
}

fn cases() -> [Case; 4] {
    [
        Case {
            what: "a cycle",
            break_it: |f| {
                let (root, leaf) = (f.id_of(1), f.id_of(4));
                let leaf = f.owner.tree_mut().get_mut(leaf).expect("a live node");
                leaf.add_child(root);
            },
            finding: SemanticsDiagnostic::MalformedTree(TreeDefect::NodeReachedTwice),
            read: Err(WireReadError::Malformed),
        },
        Case {
            what: "a child under two parents",
            break_it: |f| {
                let (group, item) = (f.id_of(3), f.id_of(4));
                let group = f.owner.tree_mut().get_mut(group).expect("a live node");
                group.add_child(item);
            },
            finding: SemanticsDiagnostic::MalformedTree(TreeDefect::NodeReachedTwice),
            read: Err(WireReadError::Malformed),
        },
        Case {
            what: "two siblings under one identity",
            break_it: |f| {
                f.add(Some(2), 4, (60.0, 0.0, 50.0, 20.0), |c| c.set_label("Twin"));
            },
            finding: SemanticsDiagnostic::MalformedTree(TreeDefect::SharedIdentity),
            read: Err(WireReadError::Malformed),
        },
        Case {
            what: "two nodes that claim focus",
            break_it: |f| {
                for item in [4, 5] {
                    let item = f.id_of(item);
                    let item = f.owner.tree_mut().get_mut(item).expect("a live node");
                    item.config_mut().set_focused(true);
                }
            },
            finding: SemanticsDiagnostic::AmbiguousFocus,
            read: Ok(()),
        },
    ]
}

/// Each defect is queued once by the flush that meets it, whether the window published before it
/// or not, and the flush and the reads after it raise no event.
#[test]
fn a_defect_of_the_tree_is_queued_by_its_publication_and_never_logged_by_it_or_a_read() {
    for case in cases() {
        for published_before in [false, true] {
            let what = format!("{}, published before: {published_before}", case.what);
            let mut f = sound();
            if published_before {
                f.flush();
            }
            (case.break_it)(&mut f);
            let (events, findings) = events_of(|| {
                f.owner.flush();
                f.owner.take_diagnostics()
            });
            assert_eq!(&findings, std::slice::from_ref(&case.finding), "{what}");
            assert_eq!(events, 0, "a publication logs nothing: {what}");

            let (events, read) = events_of(|| {
                // The kept tree goes, so the read translates the whole tree again.
                f.owner.release_agent_tree();
                let read = f.owner.read_wire(&ReadQuery::default(), placement());
                read.map(|_| ())
            });
            assert_eq!(read, case.read, "{what}");
            assert_eq!(events, 0, "a read logs nothing: {what}");
        }
    }
}

/// A callback installed over a tree with a defect hears nothing, and the flush after it queues the
/// defect; one installed over an ambiguous focus hears the tree, which queues it at once.
#[test]
fn an_installed_callback_queues_what_its_first_publication_finds() {
    for case in cases() {
        let mut f = sound();
        f.flush();
        (case.break_it)(&mut f);
        let (events, findings) = events_of(|| {
            f.owner.set_callback(Rc::new(|_| {}));
            f.owner.flush();
            f.owner.take_diagnostics()
        });
        assert_eq!(findings, [case.finding], "{}", case.what);
        assert_eq!(events, 0, "{}", case.what);
    }
}

/// A defect is reported once for as long as it lasts, over changes elsewhere and a publication
/// asked for anew, and again when it comes back after a sound tree was published.
#[test]
fn a_defect_that_lasts_is_queued_once_and_again_when_it_returns() {
    for case in cases() {
        let mut f = sound();
        (case.break_it)(&mut f);
        f.flush();
        let first = f.owner.take_diagnostics();
        assert_eq!(first, std::slice::from_ref(&case.finding));

        let label = |f: &mut Fixture, text: &'static str| {
            let root = f.id_of(1);
            let root = f.owner.tree_mut().get_mut(root).expect("a live root");
            root.config_mut().set_label(text);
        };
        label(&mut f, "Renamed");
        f.flush();
        // With nothing changed, and then with the whole tree asked for anew.
        f.flush();
        f.owner.schedule_full_publish();
        f.flush();
        assert_eq!(
            f.owner.take_diagnostics(),
            [],
            "{} is still there",
            case.what
        );

        for finding in [None, Some(case.finding)] {
            let mut next = sound();
            if finding.is_some() {
                (case.break_it)(&mut next);
            }
            std::mem::swap(f.owner.tree_mut(), next.owner.tree_mut());
            f.flush();
            assert_eq!(
                f.owner.take_diagnostics(),
                Vec::from_iter(finding),
                "{}",
                case.what
            );
        }
    }
}

/// A window whose tree went shows no defect, so a tree after it with the same one is reported.
#[test]
fn a_defect_that_returns_after_the_tree_went_is_queued_again() {
    for case in cases() {
        let mut f = sound();
        (case.break_it)(&mut f);
        f.flush();
        let first = f.owner.take_diagnostics();
        assert_eq!(first, std::slice::from_ref(&case.finding));

        f.owner.clear();
        f.flush();
        assert_eq!(f.owner.take_diagnostics(), []);

        let mut next = sound();
        (case.break_it)(&mut next);
        std::mem::swap(f.owner.tree_mut(), next.owner.tree_mut());
        f.flush();
        assert_eq!(f.owner.take_diagnostics(), [case.finding], "{}", case.what);
    }
}

/// A root with no identity cannot be published, which is no defect of the tree: nothing is
/// delivered and nothing is reported.
#[test]
fn a_root_with_no_identity_is_no_finding() {
    let mut f = Fixture::new();
    let root = f.owner.insert(SemanticsNode::new());
    f.owner.set_root(Some(root));
    assert_eq!(f.owner.flush(), 0);
    assert_eq!(f.owner.take_diagnostics(), []);
    assert!(f.owner.to_accesskit_tree_update(None).is_none());
}

/// A node given its sibling's identity through a borrow, which the tree's index does not see, is
/// listed once by their parent: an adapter's tree takes the update.
#[test]
fn an_identity_repeated_through_a_borrow_is_listed_once() {
    let mut f = sound();
    f.add(Some(2), 6, (60.0, 0.0, 50.0, 20.0), |_| {});
    let received = Rc::new(RefCell::new(Vec::<TreeUpdate>::new()));
    let sink = Rc::clone(&received);
    f.owner.set_callback(Rc::new(move |update| {
        sink.borrow_mut().push(update.clone());
    }));
    f.flush();

    let (parent, twin) = (f.id_of(2), f.id_of(6));
    let twin = f.owner.tree_mut().get_mut(twin).expect("a live node");
    *twin = SemanticsNode::new().with_source_render_id(render_id(4, 5));
    twin.set_parent(Some(parent));
    let parent = f.owner.tree_mut().get_mut(parent).expect("a live node");
    parent.config_mut().set_label("Renamed");
    f.flush();

    let received = received.borrow();
    let sent = received.iter().flat_map(|update| &update.nodes);
    for (id, node) in sent {
        let mut listed = node.children().to_vec();
        listed.sort_unstable();
        listed.dedup();
        assert_eq!(
            listed.len(),
            node.children().len(),
            "{id:?} lists a child twice"
        );
    }
    assert!(received.len() > 1, "the change was delivered");
}

/// A disposed owner reports nothing of the tree it held, taken before or not, and the first tree
/// after it is reported whatever was found before.
#[test]
fn a_disposed_owner_forgets_what_it_found() {
    let clash = |f: &mut Fixture| {
        for item in [4, 6] {
            f.add(Some(2), 10 + item, (0.0, 0.0, 50.0, 20.0), |c| {
                c.set_label("Item");
                c.set_identifier("item");
            });
        }
    };
    let mut breaks: Vec<(&str, Box<dyn Fn(&mut Fixture)>)> = cases()
        .into_iter()
        .map(|case| {
            (
                case.what,
                Box::new(case.break_it) as Box<dyn Fn(&mut Fixture)>,
            )
        })
        .collect();
    // Clashes are looked for in debug builds only.
    if cfg!(debug_assertions) {
        breaks.push(("siblings that share an identifier", Box::new(clash)));
    }
    for (what, break_it) in breaks {
        let mut once = sound();
        break_it(&mut once);
        once.flush();
        let found = once.owner.take_diagnostics();
        assert_eq!(found.len(), 1, "{what}");

        for taken in [true, false] {
            let mut f = sound();
            break_it(&mut f);
            f.flush();
            if taken {
                assert_eq!(f.owner.take_diagnostics(), found, "{what}");
            }
            let root = f.id_of(1);
            f.owner.add_child(root, root);
            f.owner.dispose();
            assert_eq!(f.owner.take_diagnostics(), [], "{what}, taken: {taken}");

            let mut next = sound();
            break_it(&mut next);
            std::mem::swap(f.owner.tree_mut(), next.owner.tree_mut());
            f.owner.enable();
            f.owner.set_callback(Rc::new(|_| {}));
            f.owner.flush();
            assert_eq!(f.owner.take_diagnostics(), found, "{what}, taken: {taken}");
        }
    }
}

/// An edit the tree refuses is handed on by the owner's next report, once, in order and to a bound,
/// and raises no event.
#[test]
fn a_refused_edit_is_reported_with_the_diagnostics_and_never_logged() {
    let refusals: [fn(&mut Fixture) -> RefusedEdit; 5] = [
        |f| {
            let (child, tree) = (f.id_of(4), f.owner.tree_mut());
            let parent = tree.insert_over(SemanticsNode::new(), &[child]);
            RefusedEdit::ChildLeftOut { parent, child }
        },
        |f| {
            let (parent, child) = (f.id_of(4), f.id_of(5));
            let tree = f.owner.tree_mut();
            assert!(
                tree.replace_over(parent, SemanticsNode::new(), &[child])
                    .is_some()
            );
            RefusedEdit::ChildLeftOut { parent, child }
        },
        |f| {
            let node = f.id_of(4);
            f.owner.add_child(node, node);
            RefusedEdit::CyclicLink {
                parent: node,
                child: node,
            }
        },
        |f| {
            let (parent, child) = (f.id_of(4), f.id_of(1));
            f.owner.add_child(parent, child);
            RefusedEdit::CyclicLink { parent, child }
        },
        |f| {
            let (node, below) = (f.id_of(2), f.id_of(4));
            let tree = f.owner.tree_mut();
            tree.get_mut(below).expect("a live node").add_child(node);
            assert!(tree.remove(node).is_none());
            RefusedEdit::CycleBelow { node }
        },
    ];
    for refusal in refusals {
        let mut f = sound();
        let (events, edit) = events_of(|| {
            let edit = refusal(&mut f);
            // A wrong assembly can refuse one for every node: the first few are kept.
            let root = f.id_of(1);
            for _ in 0..100 {
                f.owner.add_child(root, root);
            }
            edit
        });
        assert_eq!(events, 0, "an edit logs nothing: {edit}");
        let root = f.id_of(1);
        let again = RefusedEdit::CyclicLink {
            parent: root,
            child: root,
        };
        let refused = std::iter::once(edit).chain(std::iter::repeat_n(again, 7));
        let refused = Vec::from_iter(refused.map(SemanticsDiagnostic::RefusedEdit));
        assert_eq!(f.owner.take_diagnostics(), refused);
        assert_eq!(f.owner.take_diagnostics(), [], "taken once: {edit}");
    }
}

/// A custom action added without its label is not offered, and the publication of the node that
/// declares it, or of the one it was merged into, says so.
#[test]
fn a_custom_action_without_a_label_is_reported_by_its_nodes_publication() {
    let bare = |config: &mut SemanticsConfiguration| {
        config.add_action(
            SemanticsAction::CustomAction,
            SemanticsActionHandler::new(|_| {}),
        );
    };
    let merged = |config: &mut SemanticsConfiguration| {
        let mut part = SemanticsConfiguration::new();
        bare(&mut part);
        config.absorb(&part);
    };
    let declare: [&dyn Fn(&mut SemanticsConfiguration); 2] = [&bare, &merged];
    for declare in declare {
        let mut f = sound();
        let (events, ()) = events_of(|| {
            f.add(Some(2), 6, (60.0, 0.0, 50.0, 20.0), |c| declare(c));
            f.owner.flush();
        });
        assert_eq!(
            events, 0,
            "neither the declaration nor the publication logs"
        );
        let node = AccessibilityNodeId::from(render_id(6, 5));
        let finding = SemanticsDiagnostic::UnlabelledCustomAction { node };
        assert_eq!(f.owner.take_diagnostics(), [finding]);

        let id = f.id_of(6);
        let declared = f.owner.tree_mut().get_mut(id).expect("a live node");
        assert!(!declared.config().has_action(SemanticsAction::CustomAction));
        declared
            .config_mut()
            .remove_action(SemanticsAction::CustomAction);
        f.flush();
        assert_eq!(f.owner.take_diagnostics(), [], "it was taken back");
    }
}

/// The refusal precedes what the publication after it finds, as the cause its effect.
#[test]
fn a_refused_edit_is_reported_before_what_the_publication_finds() {
    let mut f = sound();
    let [cycle, ..] = cases();
    (cycle.break_it)(&mut f);
    let root = f.id_of(1);
    f.owner.add_child(root, root);
    f.flush();
    let refused = RefusedEdit::CyclicLink {
        parent: root,
        child: root,
    };
    assert_eq!(
        f.owner.take_diagnostics(),
        [SemanticsDiagnostic::RefusedEdit(refused), cycle.finding]
    );
}

/// A configuration that differs only in the action it could not offer is another one, so the node
/// that gains the mistake is published and reported again.
#[test]
fn a_configuration_with_an_unlabelled_custom_action_is_not_equal_to_one_without() {
    let mut without = SemanticsConfiguration::new();
    without.set_label("Send");
    let mut with = without.clone();
    with.add_action(
        SemanticsAction::CustomAction,
        SemanticsActionHandler::new(|_| {}),
    );
    assert_ne!(with, without);
    assert_eq!(with, with.clone());
}

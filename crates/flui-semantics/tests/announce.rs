//! Announcements through the owner's two announcer nodes (ADR-0204 §4).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use flui_foundation::RenderId;
use flui_semantics::{
    AnnounceError, Announcements, Announcer, SemanticsIdentitySource, SemanticsNode,
    SemanticsOwner, TreeUpdate, Urgency,
};
use std::cell::RefCell;

fn root() -> SemanticsNode {
    let mut node = SemanticsNode::new().with_source_render_id(RenderId::new_gen(
        0,
        flui_foundation::generation::Generation::try_from(
            core::num::NonZeroU32::new(7).expect("fixture generation is non-zero"),
        )
        .expect("a fixture generation leaves the reserved bit clear"),
    ));
    node.config_mut().set_label("Window");
    node
}

fn announcements() -> Announcements {
    let ids = SemanticsIdentitySource::default()
        .allocate(2)
        .expect("a fresh source has identities");
    Announcements::new(ids[0], ids[1])
}

/// An announcer whose frame requests go nowhere: these tests flush by hand.
fn quiet_announcer(announcements: &Announcements) -> Announcer {
    announcements.announcer(Arc::new(|| {}))
}

/// An owner rooted and published once, its announcer nodes delivered, with
/// the updates it delivers and a switch that makes the next deliveries panic.
fn owner_with(
    announcements: &Announcements,
) -> (
    SemanticsOwner,
    Rc<RefCell<Vec<TreeUpdate>>>,
    Arc<AtomicBool>,
) {
    let received: Rc<RefCell<Vec<TreeUpdate>>> = Rc::default();
    let failing = Arc::new(AtomicBool::new(false));
    let sink = Rc::clone(&received);
    let fail = Arc::clone(&failing);
    let mut owner = SemanticsOwner::new(Rc::new(move |update: &TreeUpdate| {
        assert!(
            !fail.load(Ordering::SeqCst),
            "the adapter rejects the update"
        );
        sink.borrow_mut().push(update.clone());
    }));
    let root = owner.insert(root());
    owner.set_root(Some(root));
    owner.set_announcements(announcements.clone());
    owner.flush();
    (owner, received, failing)
}

/// The value the last delivered update gave the node of `urgency`.
fn delivered_value(
    received: &RefCell<Vec<TreeUpdate>>,
    announcements: &Announcements,
    urgency: Urgency,
) -> Option<String> {
    let id = accesskit::NodeId(announcements.node_id(urgency).as_u64());
    received
        .borrow()
        .last()?
        .nodes
        .iter()
        .find(|(node, _)| *node == id)
        .and_then(|(_, node)| node.value().map(str::to_owned))
}

/// The announcer nodes are the last children of the root, live at their
/// urgency, and an announcement reaches the matching node's value through
/// an incremental update that carries nothing else.
#[test]
fn announcements_reach_the_live_region_value() {
    let announcements = announcements();
    let (mut owner, received, _) = owner_with(&announcements);
    let announcer = quiet_announcer(&announcements);
    let polite = accesskit::NodeId(announcements.node_id(Urgency::Polite).as_u64());
    let assertive = accesskit::NodeId(announcements.node_id(Urgency::Assertive).as_u64());
    {
        let first = &received.borrow()[0];
        let root_id = first.tree.as_ref().expect("a full update").root;
        let (_, root) = first
            .nodes
            .iter()
            .find(|(id, _)| *id == root_id)
            .expect("the root is published");
        assert_eq!(
            &root.children()[root.children().len() - 2..],
            &[polite, assertive]
        );
        for (id, live) in [
            (polite, accesskit::Live::Polite),
            (assertive, accesskit::Live::Assertive),
        ] {
            let (_, node) = first
                .nodes
                .iter()
                .find(|(node, _)| *node == id)
                .expect("each announcer node is published");
            assert_eq!(node.role(), accesskit::Role::Label);
            assert_eq!(node.live(), Some(live));
        }
    }

    announcer
        .announce("Message sent", Urgency::Polite)
        .expect("an installed queue accepts");
    assert!(
        owner.needs_flush(),
        "an announcement is work for the next flush"
    );
    owner.flush();
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Polite).as_deref(),
        Some("Message sent")
    );
    assert_eq!(
        received.borrow().last().expect("an update").nodes.len(),
        1,
        "only the polite node changed"
    );
    assert!(
        !owner.needs_flush(),
        "a delivered announcement leaves the queue"
    );

    announcer
        .announce("Connection lost", Urgency::Assertive)
        .expect("an installed queue accepts");
    owner.flush();
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Assertive).as_deref(),
        Some("Connection lost")
    );
}

/// Messages of one frame are spoken together, and a message equal to the one
/// the node shows still changes its value, so the adapter announces it again,
/// one that itself ends in the repeat mark included; each leaves the queue.
#[test]
fn a_repeated_announcement_changes_the_value() {
    let announcements = announcements();
    let (mut owner, received, _) = owner_with(&announcements);
    let announcer = quiet_announcer(&announcements);
    announcer
        .announce("Saved", Urgency::Polite)
        .expect("accepted");
    announcer
        .announce("3 items", Urgency::Polite)
        .expect("accepted");
    owner.flush();
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Polite).as_deref(),
        Some("Saved\n3 items")
    );

    let mut values = Vec::new();
    for _ in 0..3 {
        announcer
            .announce("Saved", Urgency::Polite)
            .expect("accepted");
        owner.flush();
        values.push(delivered_value(&received, &announcements, Urgency::Polite));
    }
    assert_eq!(values.len(), 3);
    assert_ne!(values[0], values[1], "a repeat is a change");
    assert_ne!(values[1], values[2], "a second repeat is a change too");
    for value in values.iter().flatten() {
        assert_eq!(value.trim_end_matches('\u{200B}'), "Saved");
    }

    // A message that ends in the mark, announced while the node shows the
    // marked value and while it shows the unmarked one.
    let mut shown = values[2].clone();
    for _ in 0..2 {
        announcer
            .announce("Saved\u{200B}", Urgency::Polite)
            .expect("accepted");
        owner.flush();
        let value = delivered_value(&received, &announcements, Urgency::Polite);
        assert_ne!(value, shown, "a message ending in the mark is a change");
        assert!(!owner.needs_flush(), "the message left the queue");
        shown = value;
    }
}

/// A delivery that fails keeps the message queued, and the next flush
/// delivers it; a message accepted while the update was out is not cleared
/// by that update's success.
#[test]
fn a_failed_delivery_keeps_the_announcement() {
    let announcements = announcements();
    let (mut owner, received, failing) = owner_with(&announcements);
    let announcer = quiet_announcer(&announcements);
    announcer
        .announce("Uploaded", Urgency::Polite)
        .expect("accepted");
    failing.store(true, Ordering::SeqCst);
    let failed = catch_unwind(AssertUnwindSafe(|| owner.flush()));
    assert!(failed.is_err(), "the adapter panicked");
    failing.store(false, Ordering::SeqCst);
    assert!(owner.needs_flush(), "the message waits for a delivery");
    owner.flush();
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Polite).as_deref(),
        Some("Uploaded")
    );
}

/// The handle queues before it requests the frame, so the frame it requests
/// finds the message; with no one listening it drops messages and requests
/// nothing; once the presentation is gone it refuses.
#[test]
fn an_announcer_queues_then_requests_a_frame() {
    let announcements = announcements();
    let (mut owner, received, _) = owner_with(&announcements);
    let requests = Arc::new(AtomicUsize::new(0));
    let announcer = announcements.announcer({
        let requests = Arc::clone(&requests);
        Arc::new(move || {
            requests.fetch_add(1, Ordering::SeqCst);
        })
    });
    announcer
        .announce("Done", Urgency::Polite)
        .expect("an open presentation accepts");
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(owner.needs_flush(), "queued before the frame was requested");
    owner.flush();
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Polite).as_deref(),
        Some("Done")
    );

    owner.disable();
    announcer
        .announce("Nobody hears this", Urgency::Polite)
        .expect("accepted while no one listens");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "no frame for no listener"
    );
    owner.enable();
    assert!(
        !owner.needs_flush(),
        "a screen reader that connects later is not read a backlog"
    );

    drop(owner);
    drop(announcements);
    assert_eq!(
        announcer.announce("Too late", Urgency::Polite),
        Err(AnnounceError::PresentationClosed)
    );
}

/// An agent reads and locates the interface, not the announcer nodes: they
/// are published to assistive technology alone.
#[test]
fn an_agent_neither_reads_nor_locates_the_announcer_nodes() {
    let announcements = announcements();
    let (mut owner, _, _) = owner_with(&announcements);
    let announcer = quiet_announcer(&announcements);
    announcer
        .announce("Message sent", Urgency::Polite)
        .expect("an installed queue accepts");
    owner.flush();
    let tree = owner
        .read_wire(
            &flui_protocol::tree::ReadQuery::new(),
            crate::fixture::placement(),
        )
        .expect("the tree reads");
    let roots: Vec<_> = tree.nodes.roots().collect();
    let [root] = roots[..] else {
        panic!("a window has one root: {roots:?}")
    };
    assert!(
        root.children().next().is_none(),
        "the window shows no announcer node"
    );
    let located = owner
        .locate_wire(
            &flui_protocol::locator::LocateParams::new(
                flui_protocol::locator::Locator::identifier(Urgency::Polite.announcer_identifier()),
            ),
            crate::fixture::placement(),
        )
        .expect("the tree reads");
    assert!(
        located.matches.is_empty(),
        "no locator reaches an announcer node"
    );
}

/// Each delivered message enters the journal an agent reads, one entry per
/// message with the revision that delivered it; an undelivered one does not,
/// and a read after a sequence number answers only what came later.
#[test]
fn the_agent_journal_holds_each_delivered_announcement() {
    use flui_protocol::{events::AnnouncementUrgency, events::AnnouncementsParams, tree::WindowId};

    let announcements = announcements();
    let (mut owner, _, failing) = owner_with(&announcements);
    let announcer = quiet_announcer(&announcements);
    let window = WindowId::nth(1).expect("non-zero");
    announcer
        .announce("Saved", Urgency::Polite)
        .expect("accepted");
    announcer
        .announce("Connection lost", Urgency::Assertive)
        .expect("accepted");
    failing.store(true, Ordering::SeqCst);
    let _ = catch_unwind(AssertUnwindSafe(|| owner.flush()));
    failing.store(false, Ordering::SeqCst);
    assert!(
        owner
            .announcement_journal(&AnnouncementsParams::new(window))
            .entries
            .is_empty(),
        "an undelivered announcement is not journaled"
    );
    owner.flush();
    let journal = owner.announcement_journal(&AnnouncementsParams::new(window));
    let read: Vec<_> = journal
        .entries
        .iter()
        .map(|entry| (entry.seq, entry.urgency, entry.message.as_str()))
        .collect();
    assert_eq!(
        read,
        [
            (1, AnnouncementUrgency::Polite, "Saved"),
            (2, AnnouncementUrgency::Assertive, "Connection lost"),
        ]
    );
    assert!(
        journal
            .entries
            .iter()
            .all(|entry| entry.revision == owner.revision()),
        "journaled with the revision that delivered them"
    );

    announcer
        .announce("Saved", Urgency::Polite)
        .expect("accepted");
    owner.flush();
    let later = owner.announcement_journal(&AnnouncementsParams::new(window).since(2));
    assert_eq!(later.entries.len(), 1);
    assert_eq!(later.entries[0].message, "Saved", "a repeat reads unmarked");
    assert_eq!(later.dropped, 0);
}

/// The journal keeps the last 256 announcements and says how many after the
/// asked sequence number it no longer holds.
#[test]
fn the_agent_journal_counts_what_it_no_longer_holds() {
    use flui_protocol::{events::AnnouncementsParams, tree::WindowId};

    let announcements = announcements();
    let (mut owner, _, _) = owner_with(&announcements);
    let announcer = quiet_announcer(&announcements);
    for index in 0..300 {
        announcer
            .announce(format!("Item {index}"), Urgency::Polite)
            .expect("accepted");
        owner.flush();
    }
    let window = WindowId::nth(1).expect("non-zero");
    let journal = owner.announcement_journal(&AnnouncementsParams::new(window));
    assert_eq!(journal.entries.len(), 256);
    assert_eq!(journal.entries[0].seq, 45);
    assert_eq!(journal.dropped, 44);
    let capped =
        owner.announcement_journal(&AnnouncementsParams::new(window).since(299).max_entries(5));
    assert_eq!(capped.entries.len(), 1);
    assert_eq!(capped.entries[0].message, "Item 299");
    assert_eq!(capped.dropped, 0);
}

/// A root whose content lies under a clip it covers would clip its
/// children, and AccessKit's filter counts the announcer nodes, which have no
/// area, as outside it: the assertive one, with no sibling inside, would be
/// dropped and its announcements never spoken. The root never publishes the
/// flag beside them.
#[test]
fn a_root_that_clips_its_content_keeps_both_announcers() {
    use accesskit_consumer::{FilterResult, common_filter};
    use flui_foundation::geometry::Rect;

    let announcements = announcements();
    let (mut owner, received, _) = owner_with(&announcements);
    let root = owner.root().expect("the owner is rooted");
    let mut content = SemanticsNode::new().with_source_render_id(RenderId::new_gen(
        1,
        flui_foundation::generation::Generation::try_from(
            core::num::NonZeroU32::new(7).expect("fixture generation is non-zero"),
        )
        .expect("a fixture generation leaves the reserved bit clear"),
    ));
    content.config_mut().set_label("Content");
    content.set_rect(Rect::from_ltwh(0.0, 0.0, 100.0, 100.0));
    let content = owner.insert(content);
    let node = owner.get_mut(root).expect("the root is in the tree");
    node.set_rect(Rect::from_ltwh(0.0, 0.0, 100.0, 100.0));
    node.add_child(content);
    node.set_clips_children(true);
    owner.flush();

    let update = owner
        .to_accesskit_tree_update(None)
        .expect("the tree is published");
    let tree = accesskit_consumer::Tree::new(update, true);
    for urgency in [Urgency::Polite, Urgency::Assertive] {
        let node = tree
            .state()
            .node_by_tree_local_id(
                accesskit::NodeId(announcements.node_id(urgency).as_u64()),
                accesskit::TreeId::ROOT,
            )
            .expect("the announcer is published");
        assert_eq!(common_filter(&node), FilterResult::Include, "{urgency:?}");
    }
    drop(received);
}

/// Every message the journal holds, both urgencies, in the order delivered.
fn journaled(owner: &SemanticsOwner) -> Vec<String> {
    use flui_protocol::{events::AnnouncementsParams, tree::WindowId};

    let window = WindowId::nth(1).expect("non-zero");
    owner
        .announcement_journal(&AnnouncementsParams::new(window))
        .entries
        .into_iter()
        .map(|entry| entry.message)
        .collect()
}

/// At most `MAX_PENDING` messages of one urgency wait for a frame: one more
/// drops the oldest, the other urgency keeps its own, and what was dropped is
/// neither spoken nor journaled.
#[test]
fn a_full_queue_drops_the_oldest_message() {
    let announcements = announcements();
    let (mut owner, received, _) = owner_with(&announcements);
    let announcer = quiet_announcer(&announcements);
    let sent = Announcer::MAX_PENDING + 2;
    for index in 0..sent {
        announcer
            .announce(format!("Item {index}"), Urgency::Polite)
            .expect("accepted");
    }
    announcer
        .announce("Connection lost", Urgency::Assertive)
        .expect("accepted");
    owner.flush();
    let kept: Vec<String> = (2..sent).map(|index| format!("Item {index}")).collect();
    assert_eq!(kept.len(), Announcer::MAX_PENDING);
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Polite).as_deref(),
        Some(kept.join("\n").as_str())
    );
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Assertive).as_deref(),
        Some("Connection lost")
    );
    let mut expected = kept;
    expected.push("Connection lost".to_owned());
    assert_eq!(journaled(&owner), expected);
}

/// A message longer than `MAX_MESSAGE_BYTES`, counted in UTF-8 bytes, is
/// refused before it is queued; one of exactly that length is spoken.
#[test]
fn a_message_longer_than_the_bound_is_refused() {
    let announcements = announcements();
    let (mut owner, received, _) = owner_with(&announcements);
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&requests);
    let announcer = announcements.announcer(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    }));
    let max = Announcer::MAX_MESSAGE_BYTES;
    // `max` characters, one of them two bytes long: past the bound in bytes
    // though not in characters.
    let long = format!("{}é", "a".repeat(max - 1));
    assert_eq!(long.len(), max + 1);
    assert_eq!(long.chars().count(), max);
    assert!(matches!(
        announcer.announce(&long, Urgency::Polite),
        Err(AnnounceError::MessageTooLong { bytes, .. }) if bytes == max + 1
    ));
    assert_eq!(requests.load(Ordering::SeqCst), 0, "no frame for a refusal");
    assert!(!owner.needs_flush(), "a refused message is not queued");

    let exact = "a".repeat(max);
    announcer
        .announce(&exact, Urgency::Assertive)
        .expect("a message of the bound's length is accepted");
    owner.flush();
    assert_eq!(
        delivered_value(&received, &announcements, Urgency::Assertive).as_deref(),
        Some(exact.as_str())
    );
}

/// The adapter that receives an update may announce while that update is
/// out. What it accepts stays queued for the next update, however much of
/// the delivered batch the full queue dropped meanwhile (some of it, all of
/// it, or all of it and one later message), and the delivered messages are
/// journaled once, as spoken.
#[test]
fn messages_accepted_during_a_delivery_outlive_its_commit() {
    for (delivered, during) in [(10_usize, 10_usize), (3, 16), (3, 17)] {
        let announcements = announcements();
        let announcer = quiet_announcer(&announcements);
        let hook = Rc::new(RefCell::new(None::<Announcer>));
        let received: Rc<RefCell<Vec<TreeUpdate>>> = Rc::default();
        let sink = Rc::clone(&received);
        let armed = Rc::clone(&hook);
        let mut owner = SemanticsOwner::new(Rc::new(move |update: &TreeUpdate| {
            sink.borrow_mut().push(update.clone());
            if let Some(announcer) = armed.borrow_mut().take() {
                for index in 0..during {
                    announcer
                        .announce(format!("Later {index}"), Urgency::Polite)
                        .expect("accepted during the delivery");
                }
            }
        }));
        let root = owner.insert(root());
        owner.set_root(Some(root));
        owner.set_announcements(announcements.clone());
        owner.flush();

        let first: Vec<String> = (0..delivered)
            .map(|index| format!("First {index}"))
            .collect();
        for message in &first {
            announcer
                .announce(message, Urgency::Polite)
                .expect("accepted");
        }
        *hook.borrow_mut() = Some(quiet_announcer(&announcements));
        owner.flush();
        assert_eq!(
            delivered_value(&received, &announcements, Urgency::Polite),
            Some(first.join("\n")),
            "{delivered} delivered, {during} during"
        );
        assert_eq!(
            journaled(&owner),
            first,
            "{delivered} delivered, {during} during"
        );
        assert!(
            owner.needs_flush(),
            "the messages accepted during the delivery wait ({delivered}, {during})"
        );

        owner.flush();
        let later: Vec<String> = (during.saturating_sub(Announcer::MAX_PENDING)..during)
            .map(|index| format!("Later {index}"))
            .collect();
        assert_eq!(
            delivered_value(&received, &announcements, Urgency::Polite),
            Some(later.join("\n")),
            "{delivered} delivered, {during} during"
        );
        assert_eq!(journaled(&owner).len(), delivered + later.len());
    }
}

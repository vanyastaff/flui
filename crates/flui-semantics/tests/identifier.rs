//! The author's stable identifier (ADR-0240), through the public API: what
//! publication exports, what assistive technology never hears, and what the
//! merge and boundary rules do with it.

use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{DevicePixelRatio, Rect};
use flui_protocol::tree::{ElementId, Place, ReadQuery, WindowId};
use flui_semantics::{
    AccessibilityNodeId, DuplicateIdentifier, Placement, SemanticsConfiguration,
    SemanticsDiagnostic, SemanticsNode, SemanticsOwner, SemanticsRole, TreeUpdate,
};
use std::cell::RefCell;

const IDENTIFIER: &str = "row-7-delete";

fn render_id(index: u32) -> RenderId {
    RenderId::new_gen(
        index,
        flui_foundation::generation::Generation::try_from(
            core::num::NonZeroU32::new(5).expect("fixture generation is non-zero"),
        )
        .expect("a fixture generation leaves the reserved bit clear"),
    )
}

/// A labelled button named by [`IDENTIFIER`] under a window root, published
/// once: the update the adapter received and the owner that sent it.
fn published_button() -> (SemanticsOwner, TreeUpdate) {
    let received: Rc<RefCell<Vec<TreeUpdate>>> = Rc::default();
    let sink = Rc::clone(&received);
    let mut owner = SemanticsOwner::new(Rc::new(move |update: &TreeUpdate| {
        sink.borrow_mut().push(update.clone());
    }));
    let mut root = SemanticsNode::new().with_source_render_id(render_id(1));
    root.set_rect(Rect::from_ltwh(0.0, 0.0, 200.0, 100.0));
    root.config_mut().set_label("Inbox");
    let root = owner.insert(root);
    let mut button = SemanticsNode::new().with_source_render_id(render_id(2));
    button.set_rect(Rect::from_ltwh(10.0, 10.0, 80.0, 30.0));
    let config = button.config_mut();
    config.set_role(SemanticsRole::Button);
    config.set_label("Delete");
    config.set_identifier(IDENTIFIER);
    let button = owner.insert(button);
    owner.add_child(root, button);
    owner.set_root(Some(root));
    owner.flush();
    let update = received
        .borrow_mut()
        .pop()
        .expect("the first flush publishes the tree");
    (owner, update)
}

fn button_id() -> AccessibilityNodeId {
    AccessibilityNodeId::from(render_id(2))
}

/// The published AccessKit node of the button.
fn published_node(update: &TreeUpdate) -> &accesskit::Node {
    update
        .nodes
        .iter()
        .find(|(id, _)| id.0 == button_id().as_u64())
        .map(|(_, node)| node)
        .expect("the button is published")
}

/// The button as an agent reads it from the wire.
fn wire_button(owner: &SemanticsOwner) -> flui_protocol::tree::Node {
    let element =
        ElementId::from_u64(button_id().as_u64()).expect("an accessibility id is non-zero");
    let placement = Placement::new(
        DevicePixelRatio::try_new(1.0).expect("1 is a ratio"),
        WindowId::nth(1).expect("non-zero"),
    );
    owner
        .read_wire(&ReadQuery::new().root(element), placement)
        .expect("the published tree reads")
        .nodes
        .first()
        .expect("one root")
        .node()
        .clone()
}

/// A configuration that names its node and says `label`.
fn named(label: &str, identifier: &str) -> SemanticsConfiguration {
    let mut config = SemanticsConfiguration::new();
    config.set_label(label);
    config.set_identifier(identifier);
    config
}

/// One claim ADR-0240 makes about the identifier, and whether it holds.
struct Claim {
    claim: &'static str,
    holds: fn() -> bool,
}

/// Exported, never announced, carried into the node that absorbs it (first
/// wins, a parent keeps its own), and no boundary of its own: every claim holds.
#[test]
fn the_identifier_is_exported_unannounced_no_boundary_and_joins_first_wins() {
    let claims = [
        Claim {
            claim: "exported to the adapter as author_id",
            holds: || published_node(&published_button().1).author_id() == Some(IDENTIFIER),
        },
        Claim {
            claim: "exported on the wire as identifier, not automation_id",
            holds: || {
                let node = wire_button(&published_button().0);
                node.identifier.as_deref() == Some(IDENTIFIER) && node.automation_id.is_none()
            },
        },
        Claim {
            claim: "not announced: the adapter's name, description and value leave it out",
            holds: || {
                let (_, update) = published_button();
                let node = published_node(&update);
                node.label() == Some("Delete")
                    && node.description().is_none()
                    && node.value().is_none()
                    && node.tooltip().is_none()
            },
        },
        Claim {
            claim: "not announced: the wire name, description and value leave it out",
            holds: || {
                let node = wire_button(&published_button().0);
                node.name.as_deref() == Some("Delete")
                    && node.description.is_none()
                    && node.value.is_none()
            },
        },
        Claim {
            claim: "joins: a parent with none takes the identifier, and not as text",
            holds: || {
                let mut parent = SemanticsConfiguration::new();
                parent.set_label("Row 7");
                parent.absorb(&named("Delete", IDENTIFIER));
                parent.identifier() == Some(IDENTIFIER)
                    && parent
                        .label()
                        .is_some_and(|label| !label.contains(IDENTIFIER))
            },
        },
        Claim {
            claim: "joins first wins: the first of two absorbed identifiers names the parent",
            holds: || {
                let mut parent = SemanticsConfiguration::new();
                parent.set_label("Row 7");
                parent.absorb(&named("Delete", IDENTIFIER));
                parent.absorb(&named("Edit", "edit"));
                parent.identifier() == Some(IDENTIFIER)
            },
        },
        Claim {
            claim: "two identifiers are two nodes: a parent named otherwise refuses the node, \
                    even a parent that names itself and says nothing else",
            holds: || {
                let mut bare_parent = SemanticsConfiguration::new();
                bare_parent.set_identifier("row-7");
                named("Row 7", "row-7").can_absorb(&named("Delete", "row-7"), false)
                    && !named("Row 7", "row-7").can_absorb(&named("Delete", IDENTIFIER), false)
                    && !bare_parent.can_absorb(&named("Delete", IDENTIFIER), false)
                    && !named("Edit", "edit").can_join(&named("Delete", IDENTIFIER), false)
            },
        },
        Claim {
            claim: "joins first wins: a parent keeps its own identifier",
            holds: || {
                let mut parent = named("Row 7", "row-7");
                parent.absorb(&named("Delete", IDENTIFIER));
                parent.identifier() == Some("row-7")
            },
        },
        Claim {
            claim: "no boundary: setting it forms no node and annotates nothing",
            holds: || {
                let mut config = SemanticsConfiguration::new();
                config.set_identifier(IDENTIFIER);
                config.identifier() == Some(IDENTIFIER)
                    && !config.is_semantics_boundary()
                    && !config.has_been_annotated()
            },
        },
        Claim {
            claim: "no boundary: an identifier alone contributes nothing to a parent",
            holds: || {
                // A parent with no identifier, so a carried one would show.
                let mut parent = SemanticsConfiguration::new();
                parent.set_label("Row 7");
                let before = parent.clone();
                let mut child = SemanticsConfiguration::new();
                child.set_identifier(IDENTIFIER);
                parent.can_absorb(&child, false) && {
                    parent.absorb(&child);
                    parent == before && parent.identifier().is_none()
                }
            },
        },
        Claim {
            claim: "a disabled control joins no node with a user action; a disabled node above still absorbs one",
            holds: || {
                let mut row = SemanticsConfiguration::new();
                row.set_label("Row 7");
                row.add_action(
                    flui_semantics::SemanticsAction::Click,
                    flui_semantics::SemanticsActionHandler::new(|_| {}),
                );
                let mut toggle = SemanticsConfiguration::new();
                toggle.set_label("Wi-Fi");
                toggle.set_enabled(Some(false));
                let mut label = SemanticsConfiguration::new();
                label.set_label("Network");
                !row.can_absorb(&toggle, false)
                    && toggle.can_absorb(&row, false)
                    && !toggle.can_join(&row, false)
                    && !row.can_join(&toggle, false)
                    && label.can_absorb(&toggle, false)
            },
        },
    ];
    let failed: Vec<&str> = claims
        .iter()
        .filter(|claim| !(claim.holds)())
        .map(|claim| claim.claim)
        .collect();
    assert!(
        failed.is_empty(),
        "these identifier claims fail: {failed:#?}"
    );
}

/// Siblings that share an identifier break its one rule (ADR-0240 §4): the
/// read reports the clash beside the tree, naming the parent and every
/// sibling carrying it, and publishes the identifiers as written. The same
/// identifier on nodes that are not siblings is no clash, siblings are the
/// children an agent sees (a child lifted out of an unlabelled container is
/// one), and the check covers the children of a node whose children the
/// budget leaves out.
#[test]
fn siblings_sharing_an_identifier_are_reported_and_published_as_written() {
    let mut owner = SemanticsOwner::new(Rc::new(|_: &TreeUpdate| {}));
    let node = |index: u32, label: &str, identifier: Option<&str>| {
        let mut node = SemanticsNode::new().with_source_render_id(render_id(index));
        node.set_rect(Rect::from_ltwh(0.0, f64::from(index) * 10.0, 80.0, 10.0));
        let config = node.config_mut();
        if !label.is_empty() {
            config.set_label(label);
        }
        if let Some(identifier) = identifier {
            config.set_identifier(identifier);
        }
        node
    };
    let root = owner.insert(node(1, "List", None));
    let first = owner.insert(node(2, "Delete", Some("delete")));
    let second = owner.insert(node(3, "Delete", Some("delete")));
    let other = owner.insert(node(4, "Archive", Some("archive")));
    let group = owner.insert(node(5, "Group", None));
    let cousin = owner.insert(node(6, "Delete", Some("delete")));
    let container = owner.insert(node(7, "", None));
    let lifted = owner.insert(node(8, "Delete", Some("delete")));
    for child in [first, second, other, group, container] {
        owner.add_child(root, child);
    }
    owner.add_child(group, cousin);
    owner.add_child(container, lifted);
    owner.set_root(Some(root));
    owner.flush();

    let element = |index: u32| {
        ElementId::from_u64(AccessibilityNodeId::from(render_id(index)).as_u64())
            .expect("an accessibility id is non-zero")
    };
    let placement = Placement::new(
        DevicePixelRatio::try_new(1.0).expect("1 is a ratio"),
        WindowId::nth(1).expect("non-zero"),
    );
    let clash = vec![flui_protocol::tree::TreeDiagnostic::DuplicateIdentifier {
        identifier: "delete".into(),
        parent: element(1),
        elements: vec![element(2), element(3), element(8)],
    }];

    let tree = owner
        .read_wire(&ReadQuery::new(), placement)
        .expect("the published tree reads");
    assert_eq!(tree.diagnostics, clash, "the whole read");
    let published: Vec<Option<&str>> = tree
        .nodes
        .roots()
        .flat_map(Place::children)
        .map(|child| child.node().identifier.as_deref())
        .collect();
    assert_eq!(
        published,
        [
            Some("delete"),
            Some("delete"),
            Some("archive"),
            None,
            Some("delete")
        ],
        "the identifiers are published as their authors wrote them"
    );

    let shallow = owner
        .read_wire(&ReadQuery::new().max_depth(0), placement)
        .expect("the published tree reads");
    assert!(shallow.truncated);
    assert_eq!(
        shallow.diagnostics, clash,
        "a read that leaves the children out"
    );

    let below = owner
        .read_wire(&ReadQuery::new().root(element(5)), placement)
        .expect("the group reads");
    assert_eq!(below.diagnostics, Vec::new(), "an only child is no clash");
}

/// Debug builds queue a clash for the frame driver to report once it is
/// published, not on every flush, and again when an incremental publish
/// changes who shares the identifier.
#[test]
fn debug_builds_queue_a_published_clash_once_per_shape() {
    if !cfg!(debug_assertions) {
        return;
    }
    let mut owner = SemanticsOwner::new(Rc::new(|_: &TreeUpdate| {}));
    let node = |index: u32, identifier: &str| {
        let mut node = SemanticsNode::new().with_source_render_id(render_id(index));
        node.set_rect(Rect::from_ltwh(0.0, f64::from(index) * 10.0, 80.0, 10.0));
        let config = node.config_mut();
        config.set_label("Row");
        config.set_identifier(identifier);
        node
    };
    let mut root = SemanticsNode::new().with_source_render_id(render_id(1));
    root.set_rect(Rect::from_ltwh(0.0, 0.0, 200.0, 100.0));
    root.config_mut().set_label("List");
    let root = owner.insert(root);
    let rows: Vec<_> = [(2, "delete"), (3, "delete"), (4, "archive")]
        .into_iter()
        .map(|(index, identifier)| owner.insert(node(index, identifier)))
        .collect();
    for &row in &rows {
        owner.add_child(root, row);
    }
    owner.set_root(Some(root));
    let id = |index: u32| AccessibilityNodeId::from(render_id(index));
    type Clash = (String, AccessibilityNodeId, Vec<AccessibilityNodeId>);
    let clashes = |owner: &mut SemanticsOwner| -> Vec<Clash> {
        owner
            .take_diagnostics()
            .into_iter()
            .map(|diagnostic| match diagnostic {
                SemanticsDiagnostic::DuplicateIdentifier(DuplicateIdentifier {
                    identifier,
                    parent,
                    siblings,
                    ..
                }) => (identifier.to_string(), parent, siblings),
                other => panic!("only clashes are expected, got {other:?}"),
            })
            .collect()
    };
    let clash = |siblings: Vec<AccessibilityNodeId>| vec![("delete".to_owned(), id(1), siblings)];

    owner.flush();
    assert_eq!(
        clashes(&mut owner),
        clash(vec![id(2), id(3)]),
        "first publish"
    );

    owner.mark_dirty(rows[0]);
    owner.flush();
    assert_eq!(clashes(&mut owner), Vec::new(), "an unchanged clash");

    owner
        .get_mut(rows[2])
        .expect("the row is in the tree")
        .config_mut()
        .set_identifier("delete");
    owner.flush();
    assert_eq!(
        clashes(&mut owner),
        clash(vec![id(2), id(3), id(4)]),
        "a sibling joining the clash"
    );
}

/// An identifier on a node that publishes nothing else (no role, label or
/// text) is reported beside the read, naming the node it is lifted into:
/// the agent and the AccessKit adapters lift such a node, so nothing
/// selects it, and the author learns why, in the order the read reaches
/// the nodes they are lifted into. A node the identifier keeps visible, a
/// group, is not reported, and the tree is published as written.
#[test]
fn an_identifier_on_a_node_that_publishes_nothing_else_is_reported() {
    let mut owner = SemanticsOwner::new(Rc::new(|_: &TreeUpdate| {}));
    let node = |index: u32, configure: &dyn Fn(&mut SemanticsConfiguration)| {
        let mut node = SemanticsNode::new().with_source_render_id(render_id(index));
        node.set_rect(Rect::from_ltwh(0.0, f64::from(index) * 10.0, 80.0, 10.0));
        configure(node.config_mut());
        node
    };
    let root = owner.insert(node(1, &|c| c.set_label("Window")));
    let button = owner.insert(node(2, &|c| c.set_role(SemanticsRole::Button)));
    let inside = owner.insert(node(3, &|c| c.set_identifier("save")));
    let label = owner.insert(node(4, &|c| c.set_label("Save")));
    let bare = owner.insert(node(5, &|c| c.set_identifier("swatch")));
    let deeper = owner.insert(node(6, &|c| c.set_identifier("dot")));
    let group = owner.insert(node(7, &|c| {
        c.set_role(SemanticsRole::Group);
        c.set_identifier("legend");
    }));
    for child in [button, bare, group] {
        owner.add_child(root, child);
    }
    owner.add_child(button, inside);
    owner.add_child(inside, label);
    owner.add_child(bare, deeper);
    owner.set_root(Some(root));
    owner.flush();

    let element = |index: u32| {
        ElementId::from_u64(AccessibilityNodeId::from(render_id(index)).as_u64())
            .expect("an accessibility id is non-zero")
    };
    let unpublished = |identifier: &str, parent: u32| {
        flui_protocol::tree::TreeDiagnostic::UnpublishedIdentifier {
            identifier: identifier.into(),
            parent: element(parent),
        }
    };
    let placement = Placement::new(
        DevicePixelRatio::try_new(1.0).expect("1 is a ratio"),
        WindowId::nth(1).expect("non-zero"),
    );
    let tree = owner
        .read_wire(&ReadQuery::new(), placement)
        .expect("the published tree reads");
    assert_eq!(
        tree.diagnostics,
        [
            unpublished("swatch", 1),
            unpublished("dot", 1),
            unpublished("save", 2),
        ]
    );
    let shown: Vec<Option<&str>> = tree
        .nodes
        .roots()
        .flat_map(Place::children)
        .map(|child| child.node().identifier.as_deref())
        .collect();
    assert_eq!(shown, [None, Some("legend")], "the button and the group");
}

#[test]
fn unpublished_identifiers_are_reported_once_per_parent_and_bounded() {
    let mut owner = SemanticsOwner::new(Rc::new(|_: &TreeUpdate| {}));
    let node = |index: u32, identifier: Option<String>| {
        let mut node = SemanticsNode::new().with_source_render_id(render_id(index));
        node.set_rect(Rect::from_ltwh(0.0, 0.0, 80.0, 10.0));
        match identifier {
            Some(identifier) => node.config_mut().set_identifier(identifier),
            None => node.config_mut().set_label("Window"),
        }
        node
    };
    let root = owner.insert(node(1, None));
    // Two lifted siblings share "repeat", then 300 distinct ones follow.
    let names = ["repeat".to_owned(), "repeat".to_owned()]
        .into_iter()
        .chain((0..300).map(|index| format!("item-{index}")));
    for (index, name) in (2..).zip(names) {
        let child = owner.insert(node(index, Some(name)));
        owner.add_child(root, child);
    }
    owner.set_root(Some(root));
    owner.flush();

    let placement = Placement::new(
        DevicePixelRatio::try_new(1.0).expect("1 is a ratio"),
        WindowId::nth(1).expect("non-zero"),
    );
    let tree = owner
        .read_wire(&ReadQuery::new(), placement)
        .expect("the published tree reads");
    let reported: Vec<&str> = tree
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match diagnostic {
            flui_protocol::tree::TreeDiagnostic::UnpublishedIdentifier { identifier, .. } => {
                Some(identifier.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(reported.len(), 256, "a read reports at most 256");
    assert_eq!(reported[0], "repeat");
    assert_eq!(
        reported[1], "item-0",
        "a shared identifier is reported once"
    );
}

#[test]
fn an_identifier_lifted_under_many_parents_leaves_room_for_the_rest() {
    let mut owner = SemanticsOwner::new(Rc::new(|_: &TreeUpdate| {}));
    let node = |index: u32, configure: &dyn Fn(&mut SemanticsConfiguration)| {
        let mut node = SemanticsNode::new().with_source_render_id(render_id(index));
        node.set_rect(Rect::from_ltwh(0.0, 0.0, 80.0, 10.0));
        configure(node.config_mut());
        node
    };
    let root = owner.insert(node(1, &|c| c.set_label("Window")));
    // A row template: each of 80 rows lifts a "swatch", more rows than one
    // identifier is reported under, and a "footer" follows them.
    for row in 0..80 {
        let published = owner.insert(node(2 + 2 * row, &|c| c.set_label("Row")));
        let swatch = owner.insert(node(3 + 2 * row, &|c| c.set_identifier("swatch")));
        owner.add_child(published, swatch);
        owner.add_child(root, published);
    }
    let footer_parent = owner.insert(node(500, &|c| c.set_label("Footer")));
    let footer = owner.insert(node(501, &|c| c.set_identifier("footer")));
    owner.add_child(footer_parent, footer);
    owner.add_child(root, footer_parent);
    owner.set_root(Some(root));
    owner.flush();

    let placement = Placement::new(
        DevicePixelRatio::try_new(1.0).expect("1 is a ratio"),
        WindowId::nth(1).expect("non-zero"),
    );
    let tree = owner
        .read_wire(&ReadQuery::new(), placement)
        .expect("the published tree reads");
    let reported: Vec<&str> = tree
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match diagnostic {
            flui_protocol::tree::TreeDiagnostic::UnpublishedIdentifier { identifier, .. } => {
                Some(identifier.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        reported,
        ["swatch", "swatch", "swatch", "swatch", "footer"],
        "the first four rows, then the rest"
    );
}

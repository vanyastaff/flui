//! A label in parts: read part by part where its object has a node of its own, and whole where the
//! label goes into another node (ADR-0590 §2).

use flui_foundation::Leaf;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{RenderTester, box_node};
use flui_rendering::traits::RenderBox;
use flui_semantics::{
    SemanticsConfiguration, SemanticsNode, SemanticsRegion, SemanticsRegionKey, SemanticsRegions,
    SemanticsRole,
};

use crate::semantics_assembly::SemanticsContainer;

/// An object that reads "Say Bonjour", each word of which is a part 10 wide.
#[derive(Debug, Default)]
struct Phrase {
    value: Option<&'static str>,
    /// Its place among the members of a set.
    place: Option<usize>,
}

impl Inspect for Phrase {
    fn kind(&self) -> &'static str {
        "Phrase"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Phrase {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(20.0, 10.0)))
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_label("Say Bonjour");
        if let Some(value) = self.value {
            config.set_value(value);
        }
        if let Some(place) = self.place {
            config.set_position_in_set(place);
        }
    }

    fn semantics_regions(&self, _size: Size) -> SemanticsRegions {
        let part = |key: u32, label: &str| {
            let mut config = SemanticsConfiguration::new();
            config.set_label(label);
            let left = f64::from(key) * 10.0;
            SemanticsRegion::new(
                SemanticsRegionKey(u64::from(key)),
                Rect::from_ltwh(left, 0.0, 10.0, 10.0),
                config,
            )
        };
        SemanticsRegions {
            label_parts: vec![part(0, "Say"), part(1, "Bonjour")],
            ..SemanticsRegions::default()
        }
    }
}

/// What `of` says of the nodes of a window that holds `container`, each before those beneath it.
fn read<T>(
    container: SemanticsContainer,
    children: impl IntoIterator<Item = Phrase>,
    of: impl Fn(&SemanticsNode) -> T,
) -> Vec<T> {
    let mut node = box_node(container).label("container");
    for child in children {
        node = node.child(box_node(child));
    }
    let root = box_node(SemanticsContainer::default())
        .label("root")
        .child(node);
    let run = RenderTester::mount(root)
        .with_size(Size::new(100.0, 40.0))
        .with_semantics_enabled()
        .run_frame();
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let mut said = Vec::new();
    let mut left = vec![owner.root().expect("the outermost node forms the root")];
    while let Some(id) = left.pop() {
        let node: &SemanticsNode = owner.get(id).expect("a child of a live node is live");
        said.push(of(node));
        left.extend(node.children().iter().rev());
    }
    said
}

/// A node of its own is read by its parts and not by its label as well; a label that goes into a
/// button, or into any node that merges what is beneath it, goes whole.
#[test]
fn a_label_is_read_in_parts_only_where_it_has_a_node() {
    let boundary = || SemanticsContainer {
        boundary: true,
        ..SemanticsContainer::default()
    };
    let explicit = SemanticsContainer {
        explicit_child_nodes: true,
        ..boundary()
    };
    let mut button = SemanticsConfiguration::new();
    button.set_role(SemanticsRole::Button);
    let one = || vec![Phrase::default()];
    // Two values do not go into one node, so each phrase forms its own.
    let apart = ["1", "2"]
        .map(|value| Phrase {
            value: Some(value),
            ..Phrase::default()
        })
        .into();

    let cases: [(&str, SemanticsContainer, Vec<Phrase>, &[&str]); 4] = [
        (
            "explicit nodes",
            explicit,
            one(),
            &["-", "-", "-", "Say", "Bonjour"],
        ),
        (
            "refused by the node above",
            boundary(),
            apart,
            &["-", "-", "-", "Say", "Bonjour", "-", "Say", "Bonjour"],
        ),
        (
            "a button",
            boundary().with_configuration(button),
            one(),
            &["-", "Say Bonjour"],
        ),
        (
            "a merge",
            SemanticsContainer::merge_semantics(),
            one(),
            &["-", "Say Bonjour"],
        ),
    ];
    for (case, container, phrases, labels) in cases {
        let read = read(container, phrases, |node| {
            node.label().unwrap_or("-").to_owned()
        });
        assert_eq!(read, labels, "{case}");
    }
}

/// A reader passes over a node read in parts, so where that is a member of a set, its place is on the
/// first part.
#[test]
fn the_first_part_has_the_place_of_the_whole_in_its_set() {
    let member = Phrase {
        place: Some(2),
        ..Phrase::default()
    };
    let container = SemanticsContainer {
        boundary: true,
        explicit_child_nodes: true,
        ..SemanticsContainer::default()
    };
    let places = read(container, [member], |node| node.config().position_in_set());
    assert_eq!(places, [None, None, None, Some(2), None]);
}

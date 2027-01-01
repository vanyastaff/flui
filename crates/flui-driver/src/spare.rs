//! Where a screen of the application has more elements than what it shows takes.
//!
//! An element costs its creation, its removal and its memory whatever it does. Two shapes of the
//! widget tree have elements that another one's fields replace, with the same layout and picture:
//!
//! - **A chain of wrappers.** A `Container` holds a margin, limits, a colour, a padding and an
//!   alignment, each around the next. A chain of single wrappers that states them in that order is
//!   one `Container`.
//! - **A row of sized cells.** The tracks of a `Grid` hold the widths that a `SizedBox` or an
//!   `Expanded` around each cell states. A grid gives its cells room and no size, so only a content
//!   that stands the same in more room than it needs loses its wrapper: a text from the start edge, an
//!   alignment, a row that fills.
//!
//! What is told is only what the trees of `inspect` prove: a wrapper whose fields say that it does
//! more, that stands in another order, or that another source file states ends its chain.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

use flui_protocol::inspect::{InspectHandle, InspectNode, InspectReading, InspectValue};
use flui_protocol::tree::Place;
use serde::Serialize;

/// The elements one place has to spare on one screen before it is told: under that, the change is
/// not worth a reader's time.
const WORTH_A_LINE: usize = 50;
/// The cells of a row from which its widths are columns.
const COLUMNS: usize = 3;

/// What takes the place of a chain of wrappers.
const A_CONTAINER: &str = "one `Container` states all of it: `margin`, `width` and `height`, `color`, `padding`, `alignment`";
/// What takes the place of a row of sized cells.
const A_GRID: &str = "a `Grid` holds the widths in its `columns`, `Fixed` for a `SizedBox` and `Flex` for an \
     `Expanded`: give it `rows` of one `Flex(1.0)`, the alignment `CENTER_START` and the row's spacing \
     as `column_gap`. A cell that has to fill its column keeps its `SizedBox`";

/// A place of the application whose elements another shape has fewer of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Spare {
    /// The widgets, from the outermost: `SizedBox > Align`, or `Row of 5 sized cells`.
    pub shape: String,
    /// Where the outermost is created.
    pub created_at: String,
    /// How many of them one screen had, of the screens read the one with the most.
    pub times: usize,
    /// How many elements that screen has to spare.
    pub elements: usize,
    /// What takes their place.
    pub how: &'static str,
}

/// What the screens of a run have to spare, by the place and the shape.
#[derive(Debug, Default)]
pub struct Spares(BTreeMap<(String, String), Spare>);

impl Spares {
    /// Takes in one screen: its `widgets`, as `inspect.widget_tree` reads them with their `debug` fields,
    /// and its `renders`, as `inspect.render_tree` does. Of what a reading left out nothing is said.
    pub fn take(&mut self, widgets: &InspectReading, renders: &InspectReading) {
        let screen = Screen {
            renders: renders
                .nodes
                .iter()
                .map(|place| (&place.node().id, place.node()))
                .collect(),
        };
        let mut found = BTreeMap::new();
        for root in widgets.nodes.roots() {
            screen.walk(root, &mut found);
        }
        for (of, spare) in found {
            match self.0.get_mut(&of) {
                Some(had) if had.elements >= spare.elements => {}
                _ => {
                    self.0.insert(of, spare);
                }
            }
        }
    }

    /// The places with enough to spare to be worth a reader's time, those with the most first.
    #[must_use]
    pub fn told(self) -> Vec<Spare> {
        let mut told: Vec<_> = (self.0.into_values())
            .filter(|spare| spare.elements >= WORTH_A_LINE)
            .collect();
        told.sort_by_key(|spare| std::cmp::Reverse(spare.elements));
        told
    }
}

/// What a `Container` holds, each around the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Layer {
    Margin,
    Limits,
    Ground,
    Inset,
    Alignment,
}

/// What a wrapper states: its outermost layer and its innermost.
#[derive(Debug, Clone, Copy)]
struct Wraps {
    outer: Layer,
    inner: Layer,
}

struct Screen<'a> {
    renders: BTreeMap<&'a InspectHandle, &'a InspectNode>,
}

type Found = BTreeMap<(String, String), Spare>;

impl<'a> Screen<'a> {
    /// Looks through `from` and all below it. A tree is as deep as the application makes it, so the
    /// places left are kept in a list and not on the stack.
    fn walk(&self, from: Place<'a, InspectNode>, found: &mut Found) {
        let mut left = vec![from];
        while let Some(place) = left.pop() {
            // A chain that was told is not told again from its second wrapper.
            let place = self.chain(place, found).unwrap_or(place);
            self.row(place, found);
            left.extend(place.children());
        }
    }

    /// Takes in the chain that begins at `head`, and answers its last wrapper.
    fn chain(
        &self,
        head: Place<'a, InspectNode>,
        found: &mut Found,
    ) -> Option<Place<'a, InspectNode>> {
        // A wrapper that the framework puts around what it was given is no edit of the application's, and
        // one of another file is likely of another view, which is used without this one too.
        let file = the_apps_file(head.node())?;
        let (mut last, mut names) = (head, vec![head.node().kind.as_str()]);
        // The innermost layer stated so far; before the second wrapper a lone `Padding` at the head
        // is the margin of what follows it.
        let mut reached = match self.wraps(head.node())? {
            Wraps {
                outer: Layer::Inset,
                inner: Layer::Inset,
            } if head.node().kind == "Padding" => Layer::Margin,
            wraps => wraps.inner,
        };
        while let Some(next) =
            only_child(last).filter(|next| the_apps_file(next.node()) == Some(file))
        {
            match self.wraps(next.node()) {
                Some(wraps) if wraps.outer > reached => reached = wraps.inner,
                _ => break,
            }
            names.push(&next.node().kind);
            last = next;
        }
        if names.len() == 1 {
            return None;
        }
        note(
            found,
            head.node(),
            names.join(" > "),
            names.len() - 1,
            A_CONTAINER,
        );
        Some(last)
    }

    /// What `widget` states, where it is a wrapper that a `Container` can stand for.
    fn wraps(&self, widget: &InspectNode) -> Option<Wraps> {
        let one = |layer| {
            Some(Wraps {
                outer: layer,
                inner: layer,
            })
        };
        match widget.kind.as_str() {
            "SizedBox" | "ConstrainedBox" => one(Layer::Limits),
            "ColoredBox" => {
                let is_smooth = field(self.render(widget)?, "anti_alias")
                    .is_none_or(|smooth| *smooth == InspectValue::Bool(true));
                is_smooth.then(|| one(Layer::Ground)).flatten()
            }
            "Padding" => one(Layer::Inset),
            "Align" | "Center" => {
                let render = self.render(widget)?;
                // A factor sizes the wrapper by its child, which a `Container` does not.
                let is_plain = ["width_factor", "height_factor"]
                    .iter()
                    .all(|name| matches!(field(render, name), Some(InspectValue::None)));
                is_plain.then(|| one(Layer::Alignment)).flatten()
            }
            "Container" => self.container(widget),
            _ => None,
        }
    }

    fn container(&self, widget: &InspectNode) -> Option<Wraps> {
        let render = self.render(widget)?;
        let says = |name| field(render, name) == Some(&InspectValue::Bool(true));
        if says("hasTransform") {
            return None;
        }
        let insets = |name| matches!(field(render, name), Some(InspectValue::EdgeInsets { top, right, bottom, left }) if [top, right, bottom, left].iter().any(|edge| **edge != 0.0));
        let is_set =
            |name| field(render, name).is_some_and(|value| !matches!(value, InspectValue::None));
        let stated = [
            (insets("margin"), Layer::Margin),
            (says("hasConstraints"), Layer::Limits),
            (is_set("color") || is_set("decoration"), Layer::Ground),
            (insets("padding"), Layer::Inset),
            (is_set("alignment"), Layer::Alignment),
        ];
        let mut layers =
            (stated.into_iter()).filter_map(|(is_stated, layer)| is_stated.then_some(layer));
        let outer = layers.next()?;
        Some(Wraps {
            outer,
            inner: layers.next_back().unwrap_or(outer),
        })
    }

    /// Takes in the row that `parent` holds, where each of its cells is wrapped for its width and a grid
    /// places them alike. A row with no height of its own is left out: the grid would measure its cells
    /// to find one.
    fn row(&self, parent: Place<'a, InspectNode>, found: &mut Found) {
        let Some(row) = only_child(parent).filter(|row| row.node().kind == "Row") else {
            return;
        };
        let Some(render) = self.render(row.node()) else {
            return;
        };
        let is = |name, variant| is_variant(render, name, variant);
        if !self.has_a_height(parent.node())
            || row.node().omitted_children > 0
            || !is("cross_axis_alignment", "Center")
            || !matches!(field(render, "spacing"), Some(InspectValue::Float(gap)) if *gap >= 0.0)
        {
            return;
        }
        let (mut cells, mut spare, mut is_filled) = (0, 0, false);
        for cell in row.children() {
            cells += 1;
            let Some(content) = only_child(cell) else {
                // A spacer between the cells: a track has no cell for it.
                return;
            };
            let stands = self.stands_in_more_room(content.node());
            match cell.node().kind.as_str() {
                // It stands in no grid, so it has to be spare.
                "Expanded" if stands => is_filled = true,
                "SizedBox" if self.is_a_width(cell.node()) => {}
                _ => return,
            }
            spare += usize::from(stands);
        }
        // With no cell to take the rest, the row is as wide as its room and the grid as its columns.
        if cells >= COLUMNS && is_filled {
            let shape = format!("Row of {cells} sized cells");
            note(found, row.node(), shape, spare, A_GRID);
        }
    }

    /// Whether `content` looks the same in a room of just its size and in more: it fills what it is given,
    /// or begins at its start edge.
    fn stands_in_more_room(&self, content: &InspectNode) -> bool {
        let Some(render) = self.render(content) else {
            return false;
        };
        let is = |name, variant| is_variant(render, name, variant);
        match content.kind.as_str() {
            "Text" => {
                is("text_align", "Start")
                    || (is("text_align", "Left") && is("text_direction", "Ltr"))
            }
            "Align" | "Center" => self.wraps(content).is_some(),
            "Row" => is("main_axis_size", "Max"),
            _ => false,
        }
    }

    /// Whether `widget` fixes the height of its child, which fills it.
    fn has_a_height(&self, widget: &InspectNode) -> bool {
        let Some(render) = self.render(widget) else {
            return false;
        };
        // An alignment gives its child room and no height.
        let gives_it_on = widget.kind == "SizedBox"
            || (widget.kind == "Container" && field(render, "alignment").is_none());
        gives_it_on && is_tight(render, "height")
    }

    /// Whether `sized` states a width and no height.
    fn is_a_width(&self, sized: &InspectNode) -> bool {
        self.render(sized)
            .is_some_and(|render| is_tight(render, "width") && !is_tight(render, "height"))
    }

    fn render(&self, widget: &InspectNode) -> Option<&'a InspectNode> {
        let mut renders = widget
            .links
            .iter()
            .filter_map(|link| self.renders.get(link));
        renders.next().copied()
    }
}

/// Counts one more `shape` at the place `head` is created, where that is the application's.
fn note(found: &mut Found, head: &InspectNode, shape: String, elements: usize, how: &'static str) {
    let Some(InspectValue::Str(created_at)) = field(head, "created_at") else {
        return;
    };
    if the_apps_file(head).is_none() {
        return;
    }
    let spare =
        found
            .entry((created_at.clone(), shape))
            .or_insert_with_key(|(created_at, shape)| Spare {
                shape: shape.clone(),
                created_at: created_at.clone(),
                times: 0,
                elements: 0,
                how,
            });
    spare.times += 1;
    spare.elements += elements;
}

/// The source file that creates `widget`, where it is the application's: a dependency is built by its
/// whole path, and the sources of the framework in its own repository lie in `flui-…/src`.
fn the_apps_file(widget: &InspectNode) -> Option<&str> {
    let Some(InspectValue::Str(created_at)) = field(widget, "created_at") else {
        return None;
    };
    // `src/orders.rs:88:13`.
    let file = created_at.rsplitn(3, ':').last()?;
    let parts: Vec<_> = (Path::new(file).components())
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    let is_the_frameworks =
        |pair: &[Cow<'_, str>]| pair[0].starts_with("flui-") && pair[1] == "src";
    let is_ours = Path::new(file).is_absolute() || parts.windows(2).any(is_the_frameworks);
    (!is_ours).then_some(file)
}

/// The only child of `place`, where the reading holds all its children.
fn only_child(place: Place<'_, InspectNode>) -> Option<Place<'_, InspectNode>> {
    let mut children = place.children();
    let only = children.next()?;
    (children.next().is_none() && place.node().omitted_children == 0).then_some(only)
}

fn field<'a>(node: &'a InspectNode, name: &str) -> Option<&'a InspectValue> {
    (node.fields.iter())
        .find(|field| field.name == name)
        .map(|field| &field.value)
}

/// Whether the limits of `sized` leave its `side` no choice.
fn is_tight(sized: &InspectNode, side: &str) -> bool {
    let bound = |end: &str| field(sized, &format!("additional_{end}_{side}"));
    match (bound("min"), bound("max")) {
        (Some(InspectValue::Float(min)), Some(InspectValue::Float(max))) => min >= max,
        _ => false,
    }
}

/// Whether the field `name` is the variant `variant` of its enum.
fn is_variant(node: &InspectNode, name: &str, variant: &str) -> bool {
    matches!(field(node, name), Some(InspectValue::Variant { name, .. }) if name == variant)
}

#[cfg(test)]
mod tests {
    use flui_protocol::inspect::InspectField;

    use super::*;

    /// A place in a dependency or in the framework's own sources is not the application's to change, and one in
    /// its tests or in a package beside it is.
    #[test]
    fn a_file_of_the_framework_is_not_the_applications() {
        let file_of = |created_at: &str| {
            let handle = "v1".parse::<InspectHandle>().expect("a handle");
            let mut widget = InspectNode::new(handle, "SizedBox");
            let value = InspectValue::Str(created_at.to_owned());
            widget.fields.push(InspectField::new("created_at", value));
            the_apps_file(&widget).map(str::to_owned)
        };
        for (created_at, file) in [
            ("src/orders.rs:88:13", Some("src/orders.rs")),
            (
                "crates/shop/src/orders.rs:8:1",
                Some("crates/shop/src/orders.rs"),
            ),
            (
                "crates/flui-driver/tests/spare.rs:8:1",
                Some("crates/flui-driver/tests/spare.rs"),
            ),
            ("crates/flui-widgets/src/app/safe_area.rs:8:1", None),
        ] {
            assert_eq!(file_of(created_at).as_deref(), file, "{created_at}");
        }
        let root = std::env::temp_dir().join("flui-widgets-0.1.0/lib.rs");
        assert_eq!(file_of(&format!("{}:8:1", root.display())), None);
    }
}

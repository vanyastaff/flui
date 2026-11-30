//! The records of the seams this crate computes (ADR-0406 §1): [`configuration`], [`layout`]
//! and [`paint`], each the text of what a pipeline holds once a frame has run.
//!
//! Every record walks the render tree in tree order, so a render object is named by the line it
//! has in the `Configuration` and `Layout` records, counted from 1: the `Paint` record calls a
//! boundary `boundary 4` and a paint run `chunk 7` by those lines. No record holds a `RenderId`,
//! a dirty flag or a count of work, so two mounts of one view print the same three texts.

use std::hash::Hasher as _;

use flui_foundation::RenderId;
use flui_foundation::inspect::{InspectId, InspectTree, Link};
use flui_foundation::testing::record::{Kept, Names, Record};
use flui_layer::{BoundaryContent, Entry, SceneNodeId};
use flui_painting::paint::Image;
use flui_painting::{DrawCommand, DrawOp};
use rustc_hash::{FxHashMap, FxHasher};

use crate::pipeline::PipelineOwner;

/// The facts of a render object that are its layout: what it was asked, what it answered and
/// where its parent put it. The tree's other facts say what is owed (`needs_layout`,
/// `needs_paint`, `needs_semantics`), which is how a frame was reached and not what it is.
pub const LAYOUT_FACTS: &[&str] = &[
    "protocol",
    "constraints_min_width",
    "constraints_min_height",
    "constraints_max_width",
    "constraints_max_height",
    "constraints",
    "size",
    "geometry",
    "offset",
];

/// The field a leader or a follower, the render object and its layer alike, names its link by:
/// an identity the process minted, which a record prints as the order it met it in.
const MINTED: &[&str] = &["link"];

/// The fields of a layer a record prints, in a boundary's content and in a presented scene: all
/// but a picture's fingerprint, which holds across one build only and whose commands the
/// record prints in full, and a link as the order it was met in.
pub const LAYER: Kept<'static> = Kept::kind()
    .fields(Names::Except(&["content"]))
    .minted(MINTED);

/// The `Configuration` record: each render object's type and the fields it describes itself by,
/// a line a node, indented by its depth. A field that links another tree prints its name alone.
#[must_use]
pub fn configuration(owner: &PipelineOwner) -> String {
    let mut record = Record::new();
    record.tree(
        0,
        &owner.inspect(),
        Kept::kind().fields(Names::All).minted(MINTED),
    );
    record.finish()
}

/// The `Layout` record: each render object's type, its protocol, the constraints it was laid
/// out under, the size or sliver geometry it answered and its offset in its parent
/// ([`LAYOUT_FACTS`]), a line a node, indented by its depth.
#[must_use]
pub fn layout(owner: &PipelineOwner) -> String {
    let mut record = Record::new();
    record.tree(
        0,
        &owner.inspect(),
        Kept::kind().facts(Names::Only(LAYOUT_FACTS)),
    );
    record.finish()
}

/// The `Paint` record: the content the pipeline keeps for its frame node and for each repaint
/// boundary it published, boundaries in tree order, each entry of a content in paint order and
/// in the coordinates of the boundary it belongs to.
///
/// ```text
/// frame
///   slot 1
/// boundary 1 RenderView
///   Opacity  alpha=0.5  blend=SrcOver  offset=0,0
///     chunk 3
///       DrawCommand { transform: …, op: Rect { … }, payload: None }
///     slot 5
/// boundary 5 RenderRepaintBoundary
///   chunk 6
///     …
/// ```
///
/// An effect layer prints as its kind and fields with what sits under it indented, a paint run
/// as `chunk` and the line of the render object that painted it, then its commands
/// ([`write_command`]), and a child boundary as `slot` and its line. The frame's content comes
/// first: the root's slot, or the root's own paint where it is no boundary.
#[must_use]
pub fn paint(owner: &PipelineOwner) -> String {
    let tree = owner.inspect();
    let order = tree_order(&tree);
    let lines: FxHashMap<RenderId, usize> = order
        .iter()
        .enumerate()
        .map(|(index, id)| (*id, index + 1))
        .collect();
    let boundaries: FxHashMap<SceneNodeId, usize> = order
        .iter()
        .filter_map(|id| Some((owner.boundary_scene_node(*id)?, lines[id])))
        .collect();

    let mut record = Record::new();
    if let Some(frame) = owner.frame_content() {
        record.line(0, format_args!("frame"));
        write_content(&mut record, frame, &lines, &boundaries);
    }
    for id in &order {
        let Some(content) = owner.boundary_content(*id) else {
            continue;
        };
        let kind = tree.node(InspectId::from(*id)).map_or("", |view| {
            flui_foundation::inspect::Inspect::kind(view.object)
        });
        record.line(0, format_args!("boundary {} {kind}", lines[id]));
        write_content(&mut record, content, &lines, &boundaries);
    }
    record.finish()
}

/// The render objects of `tree` in tree order, a parent before its children: the nodes
/// [`Record::tree`] writes, in the order of their lines.
fn tree_order<T: InspectTree + ?Sized>(tree: &T) -> Vec<RenderId> {
    let mut order = Vec::new();
    let mut pending: Vec<InspectId> = tree.root().into_iter().collect();
    while let Some(next) = pending.pop() {
        if tree.node(next).is_none() {
            continue;
        }
        if let Link::Render(id) = next.link() {
            order.push(id);
        }
        let from = pending.len();
        pending.extend(tree.children(next));
        pending[from..].reverse();
    }
    order
}

/// The entries of `content`, each under the effect it sits under.
fn write_content(
    record: &mut Record,
    content: &BoundaryContent,
    lines: &FxHashMap<RenderId, usize>,
    boundaries: &FxHashMap<SceneNodeId, usize>,
) {
    let mut effects = content.effect_layers();
    // The depth each entry so far was written at, which an entry under it adds one to.
    let mut depths: Vec<usize> = Vec::with_capacity(content.entries().len());
    for entry in content.entries() {
        let depth = entry.parent().map_or(1, |effect| depths[effect.get()] + 1);
        depths.push(depth);
        match entry {
            Entry::Effect { .. } => {
                let (_, layer) = effects
                    .next()
                    .expect("BUG: each effect entry has a layer, in paint order");
                record.node(depth, layer, LAYER);
            }
            Entry::Chunk { chunk, .. } => {
                match lines.get(&chunk.owner()) {
                    Some(line) => record.line(depth, format_args!("chunk {line}")),
                    None => record.line(depth, format_args!("chunk of no render object")),
                }
                for command in chunk.commands() {
                    write_command(record, depth + 1, command);
                }
            }
            Entry::Slot { node, .. } => match boundaries.get(node) {
                Some(line) => record.line(depth, format_args!("slot {line}")),
                None => record.line(depth, format_args!("slot of no boundary")),
            },
        }
    }
}

/// Writes `command` as one line of `record` at `depth`: the transform it was recorded under,
/// its operation and the payload the operation names, as the command's `Debug` prints them.
///
/// Two kinds of operation print otherwise. One that draws an image names it by its size and a
/// digest of its pixels, where `Debug` would print every byte. One that draws a paragraph adds
/// what reached the shaper for each span, which the paragraph's `Debug` leaves out and a
/// restyled span changes nothing else of.
pub fn write_command(record: &mut Record, depth: usize, command: DrawCommand<'_>) {
    let transform = command.transform;
    match command.op {
        DrawOp::Image { image, dst, paint } => record.line(
            depth,
            format_args!(
                "DrawCommand {{ transform: {transform:?}, op: Image {{ image: {}, dst: {dst:?}, \
                 paint: {paint:?} }} }}",
                Pixels(image),
            ),
        ),
        DrawOp::ImageRegion {
            image,
            region,
            paint,
        } => record.line(
            depth,
            format_args!(
                "DrawCommand {{ transform: {transform:?}, op: ImageRegion {{ image: {}, region: \
                 {:?}, paint: {paint:?} }} }}",
                Pixels(image),
                command.payload(*region),
            ),
        ),
        DrawOp::ImageRepeat {
            image,
            dst,
            repeat,
            paint,
        } => record.line(
            depth,
            format_args!(
                "DrawCommand {{ transform: {transform:?}, op: ImageRepeat {{ image: {}, dst: \
                 {dst:?}, repeat: {repeat:?}, paint: {paint:?} }} }}",
                Pixels(image),
            ),
        ),
        DrawOp::ImageNineSlice {
            image,
            center_slice,
            dst,
            paint,
        } => record.line(
            depth,
            format_args!(
                "DrawCommand {{ transform: {transform:?}, op: ImageNineSlice {{ image: {}, \
                 center_slice: {center_slice:?}, dst: {dst:?}, paint: {paint:?} }} }}",
                Pixels(image),
            ),
        ),
        DrawOp::ImageFiltered {
            image,
            dst,
            filter,
            paint,
        } => record.line(
            depth,
            format_args!(
                "DrawCommand {{ transform: {transform:?}, op: ImageFiltered {{ image: {}, dst: \
                 {dst:?}, filter: {:?}, paint: {paint:?} }} }}",
                Pixels(image),
                command.payload(*filter),
            ),
        ),
        DrawOp::Atlas {
            image,
            sprites,
            transforms,
            colors,
            blend_mode,
            paint,
        } => record.line(
            depth,
            format_args!(
                "DrawCommand {{ transform: {transform:?}, op: Atlas {{ image: {}, sprites: \
                 {sprites:?}, transforms: {transforms:?}, colors: {colors:?}, blend_mode: \
                 {blend_mode:?}, paint: {paint:?} }} }}",
                Pixels(image),
            ),
        ),
        DrawOp::Paragraph { paragraph, .. } | DrawOp::ParagraphShadow { paragraph, .. } => record
            .line(
                depth,
                format_args!("{command:?} spans: {:?}", paragraph.describe_spans()),
            ),
        // Every other operation holds values and paths alone, which `Debug` prints whole.
        _ => record.line(depth, format_args!("{command:?}")),
    }
}

/// An image as a record names it: its size and a digest of its pixels.
struct Pixels<'a>(&'a Image);

impl std::fmt::Display for Pixels<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `FxHasher` has no seed, so an image has one digest in every process of one target.
        let mut digest = FxHasher::default();
        digest.write(self.0.data());
        write!(
            f,
            "{}x{} #{:016x}",
            self.0.width(),
            self.0.height(),
            digest.finish()
        )
    }
}

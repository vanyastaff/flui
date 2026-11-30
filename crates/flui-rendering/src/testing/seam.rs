//! The records of the seams this crate computes (ADR-0406 §1): [`configuration`], [`layout`]
//! and [`paint`], each the text of what a pipeline holds once a frame has run.
//!
//! Every record follows the pipeline's snapshot ([`PipelineOwner::inspect`], the tree
//! [`render_snapshot`](super::inspect::render_snapshot) takes), so a render object is named by
//! the line it has in the `Configuration` and `Layout` records, counted from 1: the `Paint`
//! record calls a boundary `boundary 4` and a paint run `chunk 7` by those lines. No record
//! holds a `RenderId` or a dirty flag, so two mounts of one view print the same three texts.

use std::hash::Hasher as _;

use flui_foundation::RenderId;
use flui_foundation::inspect::{Link, SnapshotNode, SnapshotQuery, snapshot};
use flui_foundation::testing::seam::{Kept, Minted, Names, Record};
use flui_layer::{BoundaryContent, Entry, SceneNodeId};
use flui_painting::paint::Image;
use flui_painting::{DrawCommand, DrawOp};
use rustc_hash::{FxHashMap, FxHasher};

use crate::pipeline::PipelineOwner;

/// The facts the render tree reports of a node that say what the node owes: how a frame was
/// reached, not what it is. Every other fact is its layout: its protocol, what it was asked,
/// what it answered, where its parent put it, and what its layout computed beyond that
/// ([`RenderObject::inspect_layout`](crate::traits::RenderObject::inspect_layout)).
pub const OWED_FACTS: &[&str] = &["needs_layout", "needs_paint", "needs_semantics"];

/// The kind a record numbers textures under.
const TEXTURE: &str = "texture";

/// The fields a render object or a layer holds an identity the process minted in, by the kind
/// of identity: a record prints one as the order it met it in among those of its kind. A
/// `LayerLink` is a leader's and a follower's `link` and the selection handles of a paragraph and
/// of an editable; a texture is the `texture` a texture box shows, which a draw command names
/// under the same kind ([`write_command`]).
const MINTED: &[Minted<'static>] = &[
    Minted::new("link", &["link", "start_handle", "end_handle"]),
    Minted::new(TEXTURE, &["texture"]),
];

/// The fields of a layer a record prints, in a boundary's content and in a presented scene: all
/// but a picture's fingerprint, which holds across one build only and whose commands the
/// record prints in full, and a link as the order it was met in.
pub const LAYER: Kept<'static> = Kept::kind()
    .fields(Names::Except(&["content"]))
    .minted(MINTED);

/// The `Configuration` record: each render object's type and the fields it describes itself by,
/// a line a node, indented by its depth.
///
/// A layout writes none of these: what it computes beyond the geometry is a fact of the node,
/// in the `Layout` record. A field that links another tree prints its name alone.
#[must_use]
pub fn configuration(owner: &PipelineOwner) -> String {
    let tree = owner.inspect();
    let mut record = Record::new();
    record.tree(0, &tree, Kept::kind().fields(Names::All).minted(MINTED));
    record.finish()
}

/// The `Layout` record: each render object's type, its protocol, the constraints it was laid
/// out under, the size or sliver geometry it answered, its offset in its parent and what its
/// layout computed beyond that, a line a node, indented by its depth: every fact of the node
/// but what it owes ([`OWED_FACTS`]).
#[must_use]
pub fn layout(owner: &PipelineOwner) -> String {
    let tree = owner.inspect();
    let mut record = Record::new();
    record.tree(
        0,
        &tree,
        Kept::kind().facts(Names::Except(OWED_FACTS)).minted(MINTED),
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
///
/// The content is what the last frame committed. A render object removed since has no line,
/// so a run it painted prints as `chunk of no render object` and a boundary it published as
/// `slot of no boundary` until the next frame paints without them.
#[must_use]
pub fn paint(owner: &PipelineOwner) -> String {
    // The render objects in the order of their lines, each with its kind.
    let nodes = snapshot(&owner.inspect(), SnapshotQuery::default()).ok();
    let order = nodes
        .iter()
        .flat_map(SnapshotNode::iter)
        .filter_map(|node| match node.id.link() {
            Link::Render(id) => Some((id, node.kind)),
            _ => None,
        })
        .collect::<Vec<(RenderId, &'static str)>>();
    let lines: FxHashMap<RenderId, usize> = order
        .iter()
        .enumerate()
        .map(|(index, (id, _))| (*id, index + 1))
        .collect();
    let boundaries: FxHashMap<SceneNodeId, usize> = order
        .iter()
        .filter_map(|(id, _)| Some((owner.boundary_scene_node(*id)?, lines[id])))
        .collect();

    let mut record = Record::new();
    if let Some(frame) = owner.frame_content() {
        record.line(0, format_args!("frame"));
        write_content(&mut record, frame, &lines, &boundaries);
    }
    for (id, kind) in &order {
        let Some(content) = owner.boundary_content(*id) else {
            continue;
        };
        record.line(0, format_args!("boundary {} {kind}", lines[id]));
        write_content(&mut record, content, &lines, &boundaries);
    }
    record.finish()
}

/// The entries of `content`, each under the effect it sits under.
fn write_content<'a>(
    record: &mut Record<'a>,
    content: &'a BoundaryContent,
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
/// Three kinds of operation print otherwise. One that draws an image names it by its size and
/// a digest of its pixels, where `Debug` would print every byte. One that draws a paragraph
/// adds what reached the shaper for each span, which the paragraph's `Debug` leaves out and
/// a restyled span changes nothing else of. One that draws a texture names it by the order
/// the record met it in, since a registry minted its id.
///
/// An image a paint's shader holds is not one of these: it prints by `Debug`, every byte.
pub fn write_command(record: &mut Record<'_>, depth: usize, command: DrawCommand<'_>) {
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
        DrawOp::Texture {
            texture_id,
            dst,
            src,
            filter_quality,
            opacity,
        } => {
            let texture = record.place(TEXTURE, texture_id.get());
            record.line(
                depth,
                format_args!(
                    "DrawCommand {{ transform: {transform:?}, op: Texture {{ texture: #{texture}, \
                     dst: {dst:?}, src: {src:?}, filter_quality: {filter_quality:?}, opacity: \
                     {opacity:?} }} }}",
                ),
            );
        }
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

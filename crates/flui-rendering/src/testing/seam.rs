//! The records of the seams this crate computes (ADR-0406 §1): [`configuration`], [`layout`],
//! [`paint`] and [`semantics`], each the text of what a pipeline holds once a frame has run.
//!
//! The `Configuration`, `Layout` and `Paint` records follow the pipeline's snapshot
//! ([`PipelineOwner::inspect`], the tree [`render_snapshot`](super::inspect::render_snapshot)
//! takes), so a render object is named by the line it has in the `Configuration` and `Layout`
//! records, counted from 1: the `Paint` record calls a boundary `boundary 4` and a paint run
//! `chunk 7` by those lines. The `Semantics` record walks the semantics tree the pipeline
//! assembled, a node by its place in that walk. No record holds a `RenderId`, a `SemanticsId` or
//! a dirty flag, so two mounts of one view print the same four texts.

use std::hash::Hasher as _;

use flui_foundation::RenderId;
use flui_foundation::inspect::{Link, SharedObject, SnapshotNode, SnapshotQuery, snapshot};
use flui_foundation::testing::seam::{Names, NodeDetails, Record};
use flui_layer::{BoundaryContent, Entry, SceneNodeId};
use flui_painting::paint::{FragmentShader, Image, ImageContent};
use flui_painting::scene3d::SurfaceContent;
use flui_painting::{DrawCommand, DrawOp, SpatialPlacement};
use rustc_hash::{FxHashMap, FxHasher};

use crate::pipeline::PipelineOwner;

/// The facts the render tree reports of a node that say what the node owes: how a frame was
/// reached, not what it is. Every other fact is its layout: its protocol, what it was asked,
/// what it answered, where its parent put it, and what its layout computed beyond that
/// ([`RenderObject::inspect_layout`](crate::traits::RenderObject::inspect_layout)), but for a
/// layout builder's `needs_build`, which says its children owe a build.
pub const OWED_FACTS: &[&str] = &["needs_layout", "needs_paint", "needs_build"];

/// The fields of a layer a record prints, in a boundary's content and in a presented scene: all
/// but a picture's fingerprint, which holds across one build only and whose commands the
/// record prints in full.
pub const LAYER: NodeDetails<'static> = NodeDetails::kind().fields(Names::Except(&["content"]));

/// The `Configuration` record: each render object's type and the fields it describes itself by,
/// a line a node, indented by its depth.
///
/// A layout writes none of these: what it computes beyond the geometry is a fact of the node,
/// in the `Layout` record. A field that links another tree prints its name alone.
#[must_use]
pub fn configuration(owner: &PipelineOwner) -> String {
    let tree = owner.inspect();
    let mut record = Record::new();
    record.tree(0, &tree, NodeDetails::kind().fields(Names::All));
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
        NodeDetails::kind().facts(Names::Except(OWED_FACTS)),
    );
    record.finish()
}

/// The `Semantics` record: each node of the semantics tree the pipeline assembled, from its
/// root, a line a node, indented by its depth: everything its configuration publishes, the
/// actions it offers, its rect and its transform, as `flui_semantics` describes a node. `None`
/// when the pipeline keeps no semantics, which is not an empty tree.
#[must_use]
pub fn semantics(owner: &PipelineOwner) -> Option<String> {
    let semantics = owner.semantics_owner()?;
    let mut record = Record::new();
    record.tree(
        0,
        semantics.tree(),
        NodeDetails::kind().fields(Names::All).facts(Names::All),
    );
    Some(record.finish())
}

/// The `Paint` record: the content the pipeline keeps for its frame node and for each repaint
/// boundary it published, boundaries in tree order, each entry of a content in paint order and
/// in the coordinates of the boundary it belongs to.
///
/// ```text
/// frame
///   slot 1
/// boundary 1 RenderRoot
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
            Link::Render(name) => owner.render_id_named(name).map(|id| (id, node.kind)),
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

/// Prints what a mesh or a card shows: an image by its pixels, a picture by its commands. A layer
/// is a part of the scene, and prints there.
fn write_surface(record: &mut Record<'_>, depth: usize, content: &SurfaceContent) {
    match content {
        SurfaceContent::Image(image) => {
            record.line(depth, format_args!("shows {}", Pixels(image)));
        }
        SurfaceContent::Picture { list, background } => {
            record.line(depth, format_args!("shows a picture over {background:?}"));
            for command in list.as_arc().as_ref() {
                write_command(record, depth + 1, command);
            }
        }
        SurfaceContent::Layer(surface) => {
            record.line(depth, format_args!("shows a layer of {:?}", surface.size));
        }
        _ => record.line(depth, format_args!("shows {content:?}")),
    }
}

/// Prints the program that draws a card: its source and uniforms, and a line for each image it
/// samples.
fn write_card_shader(record: &mut Record<'_>, depth: usize, shader: &FragmentShader) {
    record.line(
        depth,
        format_args!(
            "drawn by {:?} uniforms: {:?}",
            shader.program(),
            shader.uniform_bytes()
        ),
    );
    for (slot, sampled) in shader.images().iter().enumerate() {
        let Some(sampled) = sampled else { continue };
        record.line(
            depth + 1,
            format_args!(
                "slot {slot}: {} tiled: {:?} {:?} transform: {:?} filter: {:?}",
                sampled
                    .image
                    .as_ref()
                    .map_or_else(|| "no image".to_owned(), |image| Pixels(image).to_string()),
                sampled.tile_mode_x,
                sampled.tile_mode_y,
                sampled.transform,
                sampled.filter_quality,
            ),
        );
    }
}

/// Prints what a 3D scene or a group of cards holds, a line a part: its camera, its lights, and
/// where each mesh or card stands, with what it shows under it.
fn write_spatial(record: &mut Record<'_>, depth: usize, spatial: &SpatialPlacement) {
    match spatial {
        SpatialPlacement::Scene3d(scene) => {
            record.line(depth, format_args!("{:?}", scene.camera()));
            record.line(depth, format_args!("clear {:?}", scene.clear_color()));
            let light = scene.environment();
            let reflection = light
                .reflection
                .as_ref()
                .map(flui_painting::scene3d::EnvironmentMap::content_hash);
            record.line(
                depth,
                format_args!(
                    "environment {:?} intensity: {} reflection: {reflection:x?}",
                    light.radiance, light.intensity
                ),
            );
            for light in scene.lights() {
                record.line(depth, format_args!("{light:?}"));
            }
            for light in scene.punctual_lights() {
                record.line(depth, format_args!("{light:?}"));
            }
            for instance in scene.instances() {
                let material = &instance.material;
                record.line(
                    depth,
                    format_args!(
                        "mesh {:016x} {:?} base_color: {:?} metallic: {} roughness: {} emissive: {:?} \
                         normal_scale: {} occlusion: {} {:?} wrap: {:?} pixelated: {} second_maps: {:?} unlit: {} double_sided: {} surface_size: {:?}",
                        instance.mesh.content_hash(),
                        instance.transform,
                        material.base_color,
                        material.metallic,
                        material.roughness,
                        material.emissive,
                        material.normal_scale,
                        material.occlusion_strength,
                        material.alpha_mode,
                        material.wrap,
                        material.pixelated,
                        material.second_maps,
                        material.unlit,
                        material.double_sided,
                        material.surface_size
                    ),
                );
                if let Some(content) = &material.base_color_texture {
                    write_surface(record, depth + 1, content);
                }
                for (map, image) in [
                    ("metallic_roughness", &material.metallic_roughness_texture),
                    ("normal", &material.normal_texture),
                    ("emissive", &material.emissive_texture),
                    ("occlusion", &material.occlusion_texture),
                ] {
                    if let Some(image) = image {
                        record.line(depth + 1, format_args!("{map} {}", Pixels(image)));
                    }
                }
            }
        }
        SpatialPlacement::CardScene3d(group) => {
            record.line(
                depth,
                format_args!(
                    "{:?} perspective_distance: {}",
                    group.explicit_camera(),
                    group.perspective_distance()
                ),
            );
            for card in group.cards() {
                record.line(
                    depth,
                    format_args!(
                        "card {} by {} {:?} opacity: {} double_sided: {}",
                        card.width, card.height, card.transform, card.opacity, card.double_sided
                    ),
                );
                if let Some(shader) = &card.custom_shader {
                    write_card_shader(record, depth + 1, shader);
                }
                write_surface(record, depth + 1, &card.content);
            }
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
/// `record` met it in among its textures, since a registry minted its id. The `Paint` record
/// meets textures in paint order and the `Configuration` record in tree order, so a texture's
/// number can differ between the two: the command's chunk names the line of the box that
/// painted it, and that line names the box's texture.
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
            placement,
            paint,
        } => {
            let slice = command.payload(*placement);
            record.line(
                depth,
                format_args!(
                    "DrawCommand {{ transform: {transform:?}, op: ImageNineSlice {{ image: {}, \
                     center_slice: {:?}, dst: {:?}, paint: {paint:?} }} }}",
                    Pixels(image),
                    slice.center_slice,
                    slice.dst,
                ),
            );
        }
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
        DrawOp::Spatial { dst, spatial } => {
            let spatial = command.payload(*spatial);
            let summary = match spatial {
                SpatialPlacement::Scene3d(scene) => {
                    format!("Scene3d(msaa: {})", scene.msaa_samples())
                }
                SpatialPlacement::CardScene3d(group) => {
                    format!("CardScene3d(wboit: {})", group.uses_wboit())
                }
            };
            record.line(
                depth,
                format_args!(
                    "DrawCommand {{ transform: {transform:?}, op: Spatial {{ dst: {dst:?}, spatial: {summary} }} }}"
                ),
            );
            write_spatial(record, depth + 1, spatial);
        }
        DrawOp::Atlas {
            image,
            atlas,
            paint,
        } => {
            let atlas = command.payload(*atlas);
            record.line(
                depth,
                format_args!(
                    "DrawCommand {{ transform: {transform:?}, op: Atlas {{ image: {}, sprites: \
                     {:?}, transforms: {:?}, colors: {:?}, blend_mode: \
                     {:?}, paint: {paint:?} }} }}",
                    Pixels(image),
                    atlas.sprites,
                    atlas.transforms,
                    atlas.colors,
                    atlas.blend_mode,
                ),
            );
        }
        DrawOp::Texture {
            texture_id,
            placement,
        } => {
            let placement = command.payload(*placement);
            let texture = record.number(texture_id.shared());
            record.line(
                depth,
                format_args!(
                    "DrawCommand {{ transform: {transform:?}, op: Texture {{ texture: Texture#{texture}, \
                     dst: {:?}, src: {:?}, filter_quality: {:?}, opacity: \
                     {:?} }} }}",
                    placement.dst,
                    placement.src,
                    placement.filter_quality,
                    placement.opacity,
                ),
            );
        }
        DrawOp::NativeView { view, dst } => {
            let view = record.number(SharedObject::minted("NativeView", view.get()));
            record.line(
                depth,
                format_args!(
                    "DrawCommand {{ transform: {transform:?}, op: NativeView {{ view: \
                     NativeView#{view}, dst: {dst:?} }} }}"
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

/// An image as a record names it: its size and a digest of its pixels, or of a
/// `KTX 2.0` image's format and blocks.
struct Pixels<'a>(&'a Image);

impl std::fmt::Display for Pixels<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `FxHasher` has no seed, so an image has one digest in every process of one target.
        let mut digest = FxHasher::default();
        match self.0.content() {
            ImageContent::Pixels { bytes, .. } => digest.write(bytes),
            ImageContent::Ktx2(ktx2) => {
                digest.write_u32(ktx2.format().vk_format());
                for level in ktx2.levels() {
                    digest.write(level.bytes());
                }
            }
            _ => {}
        }
        write!(
            f,
            "{}x{} #{:016x}",
            self.0.width(),
            self.0.height(),
            digest.finish()
        )
    }
}

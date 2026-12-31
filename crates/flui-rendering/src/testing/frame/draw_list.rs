//! [`DrawList`]: the draw commands of a presented scene, owned, and the walk that places them.

use flui_foundation::RenderId;
use flui_foundation::geometry::{EdgeInsets, Matrix4, Rect};
use flui_layer::{
    BoundaryContent, Entry, EntryAddress, EntryIndex, Layer, MeshTrack, PictureMotionLayer,
    SceneNodeId, SceneVersion, TrackTime,
};
use flui_painting::styling::{Color, MeshGradient};
use flui_painting::{DrawCommandBuf, DrawOp};

/// Draw commands of a presented scene, in paint order, each placed in the window: what
/// [`FrameRun::draw_list`](crate::testing::FrameRun::draw_list) copies out of a frame of a render
/// tree, and `flui_testing`'s `Frame::draw_list` and `Frame::draw_commands` out of a window's.
///
/// An owned list a test asserts over in Rust, where `flutter_test`'s `paints` matcher
/// (`mock_canvas.dart:54`) is a pattern language (ADR-0400 §5).
#[derive(Debug, Clone, Default)]
pub struct DrawList {
    commands: Vec<DrawCommandBuf>,
}

impl DrawList {
    /// The commands of `version`'s frame whose painter `selects`; empty when no scene was
    /// presented. The frame is the first slot of the version's root, as the host's sink reads it.
    pub fn of_scene(version: Option<&SceneVersion>, selects: impl Fn(RenderId) -> bool) -> Self {
        let commands = version
            .and_then(|version| {
                let frame = version.node(version.root())?.content().slots().next()?;
                Some(scene_commands(version, frame, selects))
            })
            .unwrap_or_default();
        Self { commands }
    }

    /// The commands, in paint order.
    #[must_use]
    pub fn commands(&self) -> &[DrawCommandBuf] {
        &self.commands
    }

    /// How many commands there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether there is none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// The commands in paint order.
    pub fn iter(&self) -> std::slice::Iter<'_, DrawCommandBuf> {
        self.commands.iter()
    }

    /// How many commands `is` selects.
    #[must_use]
    pub fn count(&self, is: impl Fn(&DrawOp) -> bool) -> usize {
        self.commands
            .iter()
            .filter(|command| is(&command.op))
            .count()
    }

    /// The place in paint order of the first command `is` selects.
    #[must_use]
    pub fn position(&self, is: impl Fn(&DrawOp) -> bool) -> Option<usize> {
        self.commands.iter().position(|command| is(&command.op))
    }

    /// How many commands clip, by a rectangle, a rounded one, a superellipse or a path.
    #[must_use]
    pub fn clips(&self) -> usize {
        self.count(|op| {
            matches!(
                op,
                DrawOp::ClipRect { .. }
                    | DrawOp::ClipRRect { .. }
                    | DrawOp::ClipRSuperellipse { .. }
                    | DrawOp::ClipPath { .. }
            )
        })
    }

    /// Every rectangle drawn, in paint order: where it stands in the window, the bounding box
    /// where its command's transform rotates or skews, and the colour of its paint.
    #[must_use]
    pub fn rects(&self) -> Vec<(Rect, Color)> {
        self.commands
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, paint } => {
                    Some((command.transform.transform_rect(rect), paint.color))
                }
                _ => None,
            })
            .collect()
    }

    /// Where each rectangle painted exactly `color` stands in the window, in paint order: how a
    /// test finds a box it coloured for the purpose.
    #[must_use]
    pub fn rects_of(&self, color: Color) -> Vec<Rect> {
        self.rects()
            .into_iter()
            .filter_map(|(rect, painted)| (painted == color).then_some(rect))
            .collect()
    }

    /// The text of every paragraph drawn, in paint order; a paragraph's shadow or halo is not one.
    #[must_use]
    pub fn texts(&self) -> Vec<&str> {
        self.commands
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Paragraph { paragraph, .. } if !paragraph.is_halo() => {
                    Some(paragraph.text())
                }
                _ => None,
            })
            .collect()
    }

    /// The colour of every command that draws in one, in paint order: a shape's paint, a
    /// paragraph's and its shadow's colour, a shadow's, a fill of the canvas,
    /// the sides of a border (left, top, right, bottom). A command that
    /// draws an image or a texture, clips or saves has none.
    #[must_use]
    pub fn colors(&self) -> Vec<Color> {
        self.commands
            .iter()
            .flat_map(|command| match &command.op {
                DrawOp::Line { paint, .. }
                | DrawOp::Rect { paint, .. }
                | DrawOp::RRect { paint, .. }
                | DrawOp::RSuperellipse { paint, .. }
                | DrawOp::Circle { paint, .. }
                | DrawOp::Oval { paint, .. }
                | DrawOp::Path { paint, .. }
                | DrawOp::Arc { paint, .. }
                | DrawOp::DRRect { paint, .. }
                | DrawOp::Points { paint, .. }
                | DrawOp::Vertices { paint, .. }
                | DrawOp::Paint { paint } => vec![paint.color],
                DrawOp::MeshGradient { mesh, .. } => {
                    let mesh = command.payload(*mesh);
                    mesh.points().iter().map(|point| point.color).collect()
                }
                DrawOp::Paragraph { fill, .. } => fill.color().into_iter().collect(),
                DrawOp::Border { band } => {
                    let band = command.payload(*band);
                    let EdgeInsets {
                        top,
                        right,
                        bottom,
                        left,
                    } = band.widths;
                    std::iter::zip([left, top, right, bottom], band.colors)
                        .filter(|(width, _)| *width > 0.0)
                        .map(|(_, color)| color)
                        .collect()
                }
                DrawOp::ParagraphShadow { color, .. }
                | DrawOp::Shadow { color, .. }
                | DrawOp::BoxShadow { color, .. }
                | DrawOp::Color { color, .. }
                | DrawOp::LineMesh { color, .. }
                | DrawOp::AreaMesh { color, .. } => vec![*color],
                _ => Vec::new(),
            })
            .collect()
    }
}

impl FromIterator<DrawCommandBuf> for DrawList {
    fn from_iter<I: IntoIterator<Item = DrawCommandBuf>>(commands: I) -> Self {
        Self {
            commands: commands.into_iter().collect(),
        }
    }
}

impl IntoIterator for DrawList {
    type Item = DrawCommandBuf;
    type IntoIter = std::vec::IntoIter<DrawCommandBuf>;

    fn into_iter(self) -> Self::IntoIter {
        self.commands.into_iter()
    }
}

impl<'a> IntoIterator for &'a DrawList {
    type Item = &'a DrawCommandBuf;
    type IntoIter = std::slice::Iter<'a, DrawCommandBuf>;

    fn into_iter(self) -> Self::IntoIter {
        self.commands.iter()
    }
}

/// A draw command as the raster side shows it at a time: what [`shown_commands`] reads.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ShownCommand {
    /// The command, its transform to the window's space, moving transforms where they stand.
    pub command: DrawCommandBuf,
    /// The product of the opacity layers it stands in.
    pub opacity: f64,
    /// The colour of the innermost tint it stands in, which white ink takes.
    pub tint: Option<Color>,
    /// The bounds, in the window, of what the clip layers it stands in leave; `None` under no clip
    /// layer. A clip its own chunk records is a command.
    pub clip: Option<Rect>,
    /// Of a mesh gradient in motion, the mesh shown in place of the one the command holds.
    pub mesh: Option<MeshGradient>,
}

/// How the layers above an entry show it.
#[derive(Clone, Copy)]
struct Place<'a> {
    space: Matrix4,
    opacity: f64,
    tint: Option<Color>,
    clip: Option<Rect>,
    /// The motion of the mesh gradients in it.
    mesh: Option<&'a MeshTrack>,
    /// What draws in place of the commands in it.
    picture: Option<&'a PictureMotionLayer>,
}

impl<'a> Place<'a> {
    /// What `layer` makes of it, its tracks read at `at`.
    fn under(self, layer: &'a Layer, at: Option<TrackTime>) -> Self {
        let mut place = self;
        let clip = match layer {
            Layer::Transform(layer) => {
                let matrix = at.map_or_else(
                    || layer.transform().flattened(),
                    |at| layer.sample(at).0.flattened(),
                );
                place.space = self.space * matrix;
                return place;
            }
            Layer::ClipRect(layer) => Some(layer.bounds()),
            Layer::ClipRRect(layer) => Some(match at {
                Some(at) => layer.clip_rrect_at(at).bounding_rect(),
                None => layer.bounds(),
            }),
            Layer::ClipSuperellipse(layer) => Some(match at {
                Some(at) => layer.clip_superellipse_at(at).outer_rect(),
                None => layer.bounds(),
            }),
            Layer::ClipPath(layer) => Some(layer.bounds()),
            Layer::Opacity(layer) => {
                place.opacity *= layer.composite_at(at.unwrap_or(TrackTime::REST)).alpha();
                None
            }
            Layer::ColorFilter(layer) => {
                if let Some(track) = layer.track() {
                    place.tint = Some(track.color_at(at.unwrap_or(TrackTime::REST)));
                }
                None
            }
            Layer::MeshMotion(layer) => {
                place.mesh = Some(layer.track());
                None
            }
            Layer::PictureMotion(layer) => {
                place.picture = Some(layer);
                None
            }
            _ => None,
        };
        if let Some(bounds) = clip {
            let bounds = self.space.transform_rect(&bounds);
            place.clip = Some(match self.clip {
                Some(outer) => outer.intersect(&bounds).unwrap_or(Rect::ZERO),
                None => bounds,
            });
        }
        let offset = layer.local_translation();
        place.space = self.space * Matrix4::translation(offset.dx, offset.dy, 0.0);
        place
    }
}

/// The draw commands of the chunks under `node` in `version` whose painter
/// `selects`, in paint order, each placed in the space `node` sits in; what
/// [`DrawList::of_scene`] reads.
///
/// A content's entries are in paint order and a slot paints where it
/// stands, so the walk opens the child's content there and resumes the
/// parent's after it. An explicit stack of open contents, so a deep chain of
/// boundaries cannot overflow the test thread's stack. A follower is placed
/// as the engine places it ([`SceneVersion::follower_transform`]), and one
/// its leader does not place is skipped with everything under it, as is a mesh
/// surface's subtree, which is drawn on a mesh.
///
/// [`SceneVersion::follower_transform`]: flui_layer::SceneVersion::follower_transform
pub fn scene_commands(
    version: &SceneVersion,
    node: SceneNodeId,
    selects: impl Fn(RenderId) -> bool,
) -> Vec<DrawCommandBuf> {
    walk(version, node, None, selects)
        .into_iter()
        .map(|shown| shown.command)
        .collect()
}

/// The commands [`scene_commands`] reads, every motion track above them where it stands at `at`
/// (ADR-0439 §2).
pub fn shown_commands(
    version: &SceneVersion,
    node: SceneNodeId,
    at: TrackTime,
    selects: impl Fn(RenderId) -> bool,
) -> Vec<ShownCommand> {
    walk(version, node, Some(at), selects)
}

/// Reads the commands with the tracks at `at`, or as their layers stand at rest without one.
fn walk(
    version: &SceneVersion,
    node: SceneNodeId,
    at: Option<TrackTime>,
    selects: impl Fn(RenderId) -> bool,
) -> Vec<ShownCommand> {
    /// A content the walk is inside, and the space each of its entries so
    /// far paints its children in: `None` under a follower nothing places or a
    /// mesh surface.
    struct Open<'a> {
        node: SceneNodeId,
        content: &'a BoundaryContent,
        effects: Vec<(EntryIndex, &'a Layer)>,
        next_effect: usize,
        origin: Place<'a>,
        spaces: Vec<Option<Place<'a>>>,
    }
    fn open<'a>(
        version: &'a SceneVersion,
        node: SceneNodeId,
        above: Place<'a>,
    ) -> Option<Open<'a>> {
        let held = version.node(node)?;
        let offset = held.placement().offset();
        let content: &BoundaryContent = held.content();
        Some(Open {
            node,
            content,
            effects: content.effect_layers().collect(),
            next_effect: 0,
            origin: Place {
                space: above.space * Matrix4::translation(offset.dx, offset.dy, 0.0),
                ..above
            },
            spaces: Vec::with_capacity(content.entries().len()),
        })
    }

    let root = Place {
        space: Matrix4::IDENTITY,
        opacity: 1.0,
        tint: None,
        clip: None,
        mesh: None,
        picture: None,
    };
    let mut commands = Vec::new();
    let mut stack: Vec<Open<'_>> = open(version, node, root).into_iter().collect();
    while let Some(top) = stack.last_mut() {
        let Some(entry) = top.content.entries().get(top.spaces.len()) else {
            stack.pop();
            continue;
        };
        let under = match entry.parent() {
            None => Some(top.origin),
            Some(effect) => top.spaces[effect.get()],
        };
        let child = match entry {
            Entry::Effect { .. } => {
                let (index, layer) = *top
                    .effects
                    .get(top.next_effect)
                    .expect("BUG: each effect entry has a layer, in paint order");
                top.next_effect += 1;
                let placed = match layer {
                    Layer::Follower(_) => {
                        let address = EntryAddress {
                            node: top.node,
                            entry: index,
                        };
                        let resolved = version.follower_transform(address);
                        under.zip(resolved).map(|(under, resolved)| Place {
                            space: under.space * resolved,
                            ..under
                        })
                    }
                    // Drawn on a mesh of a scene (ADR-0438) or on a popup's surface (ADR-0536
                    // §5), at no place of the window.
                    Layer::MeshSurface(_) | Layer::Popup(_) => None,
                    layer => under.map(|under| under.under(layer, at)),
                };
                top.spaces.push(placed);
                None
            }
            Entry::Chunk { chunk, .. } => {
                top.spaces.push(under);
                // A chunk is one render object's run (ADR-0304 §2).
                if let Some(under) = under
                    && selects(chunk.owner())
                {
                    let at = at.unwrap_or(TrackTime::REST);
                    let picture = under.picture.map(|layer| layer.picture_at(at));
                    let drawn = picture.as_ref().unwrap_or(chunk.commands());
                    commands.extend(drawn.iter().map(|command| {
                        let mut command = command.to_buf();
                        command.transform = under.space * command.transform;
                        let is_mesh = matches!(command.op, DrawOp::MeshGradient { .. });
                        let track = under.mesh.filter(|_| is_mesh);
                        ShownCommand {
                            command,
                            opacity: under.opacity,
                            tint: under.tint,
                            clip: under.clip,
                            mesh: track.map(|track| track.mesh_at(at)),
                        }
                    }));
                }
                None
            }
            Entry::Slot { node: child, .. } => {
                top.spaces.push(under);
                under.map(|under| (*child, under))
            }
        };
        if let Some((child, under)) = child
            && let Some(child) = open(version, child, under)
        {
            stack.push(child);
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
    use flui_layer::{
        FollowerLayer, Layer, LayerLink, LayerNode, LayerTree, LeaderLayer, OffsetLayer,
        PictureLayer, SceneVersion,
    };
    use flui_painting::{Canvas, DrawOp, paint::Paint, styling::Color};

    /// A one-pixel swatch of `shade`, painted by a render object of that slot.
    fn swatch(shade: u8) -> LayerNode {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_origin_size(Point::ZERO, Size::new(1.0, 1.0)),
            &Paint::fill(Color::rgb(shade, 0, 0)),
        );
        LayerNode::new(Layer::Picture(PictureLayer::new(canvas.finish()))).with_render(
            flui_foundation::RenderId::new_gen(
                u32::from(shade),
                flui_foundation::generation::Generation::FIRST,
            ),
        )
    }

    fn placed(tree: &LayerTree) -> Vec<(u8, Matrix4)> {
        let version = SceneVersion::from_tree(tree);
        super::scene_commands(&version, version.root(), |_| true)
            .into_iter()
            .filter_map(|command| match command.op {
                DrawOp::Rect { paint, .. } => {
                    let shade = (paint.color.to_rgba_f32_array()[0] * 255.0).round();
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a channel the test wrote as a u8"
                    )]
                    let shade = shade as u8;
                    Some((shade, command.transform))
                }
                _ => None,
            })
            .collect()
    }

    /// A follower is placed by its leader, and one with no leader is left
    /// out with its subtree while the drawing after it is still read.
    ///
    /// Fails if the walk places a follower by its own translation (zero),
    /// takes its resolved transform as the window's or applies the
    /// follower's ancestors twice, reads an unplaced follower's subtree, or
    /// stops at it.
    #[test]
    fn followers_are_placed_by_their_leader_or_left_out() {
        let led = LayerLink::new();
        let unled = LayerLink::new();
        let mut tree = LayerTree::new(Layer::Offset(OffsetLayer::zero()));
        let root = tree.root();
        tree.push_child(
            root,
            Layer::Leader(LeaderLayer::with_offset(
                led,
                Size::new(5.0, 5.0),
                Offset::new(30.0, 40.0),
            )),
        );
        // Under a slot of its own, as an overlay boundary is: the resolved
        // transform is relative to that slot, which the walk applies above it.
        let slot = tree.push_child(
            root,
            Layer::Offset(OffsetLayer::new(Offset::new(100.0, 0.0))),
        );
        let follower = tree.push_child(slot, Layer::from(FollowerLayer::new(led)));
        tree.push_child(follower, swatch(1));
        let hidden = tree.push_child(
            root,
            Layer::from(FollowerLayer::new(unled).with_show_when_unlinked(false)),
        );
        tree.push_child(hidden, swatch(2));
        tree.push_child(root, swatch(3));

        assert_eq!(
            placed(&tree),
            [
                (1, Matrix4::translation(30.0, 40.0, 0.0)),
                (3, Matrix4::IDENTITY),
            ]
        );
    }
}

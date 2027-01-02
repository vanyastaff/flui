//! Shows pages one after another through a scene owner and a capture that keeps its frames, as a
//! window does: what did not change is neither recorded nor published again.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    sync::Arc,
};

use flui_foundation::{
    RenderId,
    geometry::{Offset, Point, RRect, RSuperellipse, Rect},
};
use flui_layer::{
    BackdropFilterLayer, BoundaryContent, Chunk, ClipPathLayer, ClipRRectLayer, ClipRectLayer,
    ClipSuperellipseLayer, ColorFilterLayer, ContentBuilder, DamageRegion, EffectLayer,
    GroupComposite, ImageFilterLayer, OpacityLayer, Placement, Scene, SceneNodeId, SceneOp,
    SceneOwner, SceneWriter, ShaderMaskLayer, SurfaceKey, TransformLayer,
};
use flui_painting::{
    AreaMesh, BlurSigma, BoxShadowSide, Canvas, FontCollection, ShapedParagraph,
    paint::{
        BlendMode, BlurStyle, ColorFilter, ColorLut, ColorMatrix, FilterAmount, FilterLength,
        FragmentProgram, Image, ImageFilter, MaskFilter, Paint, Path, Shader, TileMode,
    },
    styling::Color,
    typography::{TextSpan, TextStyle},
};

use super::page::{Ink, Item, Kind, SIDE, Shape, Step, Steps, Under};
use crate::{
    frame::damage::FramePlan,
    headless::HeadlessRenderer,
    tests::{retained_capture::RetainedCapture, support::shaped_paragraph},
};

const SURFACE: SurfaceKey = SurfaceKey::new((SIDE, SIDE), flui_foundation::SurfaceGeneration::ZERO);

/// What is under it, tinted by where it stands in the box of all of it.
const SHADE: &str = "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { \
                     return flui_input(vec2<f32>(0.0)) * vec4<f32>(uv, 1.0, 1.0); }";

/// What the draws of an image and of a text show.
#[derive(Clone)]
pub(super) struct Contents {
    image: Image,
    words: Arc<ShapedParagraph>,
    shade: FragmentProgram,
    table: ColorLut,
}

impl Contents {
    pub(super) fn new() -> Self {
        let words = TextSpan::styled("Held", TextStyle::new().with_font_size(15.0));
        Self {
            image: Image::from_rgba8(4, 4, [200, 90, 10, 255, 10, 60, 220, 128].repeat(8)),
            words: shaped_paragraph(&FontCollection::new(), words),
            shade: FragmentProgram::try_new("shade", SHADE, 0).expect("a valid program"),
            table: ColorLut::try_from_1d_rgba8(std::array::from_fn(|at| {
                let level = (at / 4) as u8;
                if at % 4 == 3 { level } else { 255 - level }
            }))
            .expect("a table"),
        }
    }
}

pub(super) struct Stage {
    owner: SceneOwner,
    capture: RetainedCapture,
    contents: Contents,
    /// The commands of each ink shown, beside the description they were recorded from.
    chunks: BTreeMap<usize, (String, Arc<Chunk>)>,
    nodes: BTreeMap<usize, PublishedNode>,
}

/// A node of the scene as it was published last.
struct PublishedNode {
    node: SceneNodeId,
    content: String,
    at: (f64, f64),
}

/// The number of the page itself, which no item has.
const ROOT: usize = 0;

impl Stage {
    pub(super) fn new(renderer: &HeadlessRenderer, contents: &Contents) -> Self {
        let owner = SceneOwner::new();
        let root = PublishedNode {
            node: owner.current().root(),
            content: String::new(),
            at: (0.0, 0.0),
        };
        Self {
            owner,
            capture: renderer.retained_capture((SIDE, SIDE)).expect("capture"),
            contents: contents.clone(),
            chunks: BTreeMap::new(),
            nodes: BTreeMap::from([(ROOT, root)]),
        }
    }

    /// Draws `page` over the frame before by the damage its patch states, and answers the pixels,
    /// or why there are none.
    pub(super) fn show(&mut self, page: &[Item]) -> Result<Vec<u8>, String> {
        let mut seen = BTreeSet::from([ROOT]);
        let mut writer = self.owner.writer();
        let mut hand = Publisher {
            writer: &mut writer,
            contents: &self.contents,
            chunks: &mut self.chunks,
            nodes: &mut self.nodes,
            seen: &mut seen,
        };
        hand.publish(ROOT, page);
        for (id, published_node) in &self.nodes {
            if !seen.contains(id) {
                writer.push(SceneOp::Retire {
                    node: published_node.node,
                });
            }
        }
        self.nodes.retain(|id, _| seen.contains(id));
        self.chunks.retain(|id, _| seen.contains(id));
        self.owner.apply(SURFACE).expect("the page applies");
        let damage = self.owner.patch_damage();
        self.draw(damage)
    }

    fn draw(&mut self, damage: DamageRegion) -> Result<Vec<u8>, String> {
        self.capture.apply_damage(damage);
        let scene = Scene::from_version(self.owner.current().clone());
        match self.capture.render_scene(&scene) {
            Ok(_) => Ok(self.capture.read_rgba().expect("readback")),
            Err(refusal) => Err(refusal.to_string()),
        }
    }

    /// Whether the last frame drew a part of the page alone.
    pub(super) fn drew_a_part(&self) -> bool {
        matches!(
            self.capture.last_plan(),
            Some(FramePlan::RetainedPartial(_))
        )
    }
}

struct Publisher<'a, 'owner> {
    writer: &'a mut SceneWriter<'owner>,
    contents: &'a Contents,
    chunks: &'a mut BTreeMap<usize, (String, Arc<Chunk>)>,
    nodes: &'a mut BTreeMap<usize, PublishedNode>,
    seen: &'a mut BTreeSet<usize>,
}

impl Publisher<'_, '_> {
    /// Publishes what changed of the node numbered `id`, which shows `items`, and of every node
    /// within it.
    fn publish(&mut self, id: usize, items: &[Item]) {
        let mut content = BoundaryContent::builder();
        let mut told = String::new();
        self.fill(items, &mut content, &mut told);
        let published_node = self
            .nodes
            .get_mut(&id)
            .expect("a node is minted by its parent");
        if published_node.content != told {
            published_node.content = told;
            self.writer.push(SceneOp::Publish {
                node: published_node.node,
                content: Arc::new(content.finish()),
            });
        }
    }

    fn fill(&mut self, items: &[Item], content: &mut ContentBuilder, told: &mut String) {
        for item in items {
            self.seen.insert(item.id);
            let owner = RenderId::new(item.id);
            match &item.kind {
                Kind::Ink(ink) => {
                    let description = format!("{ink:?}");
                    write!(told, "{}: {description};", item.id).expect("a string takes it");
                    let kept = self.chunks.get(&item.id);
                    let same = kept.filter(|(from, _)| *from == description);
                    let chunk = if let Some((_, chunk)) = same {
                        Arc::clone(chunk)
                    } else {
                        let version = self
                            .writer
                            .next_content_version()
                            .expect("a content version");
                        let mut canvas = Canvas::new();
                        draw(&mut canvas, *ink, self.contents);
                        let chunk = Arc::new(Chunk::new(owner, 0, version, canvas.finish()));
                        self.chunks
                            .insert(item.id, (description, Arc::clone(&chunk)));
                        chunk
                    };
                    content.chunk(chunk);
                }
                Kind::Under(under, items) => {
                    write!(told, "{}: {under:?} (", item.id).expect("a string takes it");
                    content.push_effect(effect(*under, self.contents), owner, 0);
                    self.fill(items, content, told);
                    content.pop_effect();
                    told.push(')');
                }
                Kind::Node { at, items } => {
                    write!(told, "{};", item.id).expect("a string takes it");
                    let writer = &mut *self.writer;
                    let published_node =
                        self.nodes.entry(item.id).or_insert_with(|| PublishedNode {
                            node: writer.mint_node(),
                            content: "not published".to_owned(),
                            at: (f64::NAN, f64::NAN),
                        });
                    let node = published_node.node;
                    let moved = published_node.at != *at;
                    published_node.at = *at;
                    content.slot(node);
                    self.publish(item.id, items);
                    if moved {
                        let placement =
                            Placement::try_new(Offset::new(at.0, at.1)).expect("a finite place");
                        self.writer.push(SceneOp::Place { node, placement });
                    }
                }
            }
        }
    }
}

fn effect(under: Under, contents: &Contents) -> EffectLayer {
    let length = FilterLength::new;
    match under {
        Under::Group {
            alpha,
            mode,
            isolated,
        } => {
            let composite = GroupComposite::new(alpha, mode);
            let composite = if isolated {
                composite.isolated()
            } else {
                composite
            };
            OpacityLayer::group(composite, Offset::ZERO).into()
        }
        Under::Cut(area, clip) => ClipRectLayer::new(area, clip).into(),
        Under::CutRound(area, radius, clip) => {
            ClipRRectLayer::new(RRect::from_rect_circular(area, radius), clip).into()
        }
        Under::CutSmooth(area, radius, clip) => {
            ClipSuperellipseLayer::new(RSuperellipse::from_rect_circular(area, radius), clip).into()
        }
        Under::CutStar(area, clip) => ClipPathLayer::new(star(area), clip).into(),
        Under::Map(map) => TransformLayer::at_rest(map).into(),
        Under::Moving(map) => TransformLayer::moving(map).into(),
        Under::Blur(sigma, edges) => ImageFilterLayer::new(ImageFilter::blur_with_tile_mode(
            length(sigma),
            length(sigma),
            edges,
        ))
        .into(),
        Under::Filter(steps) => ImageFilterLayer::new(filter(steps, contents)).into(),
        Under::Shade => ImageFilterLayer::new(
            ImageFilter::try_program(contents.shade.shader(), 0.0, 0.0).expect("no reach"),
        )
        .into(),
        Under::Tint(color, blend_mode) => {
            ColorFilterLayer::new(ColorFilter::Mode { color, blend_mode }).into()
        }
        Under::Glass {
            area,
            filter: steps,
            mode,
        } => BackdropFilterLayer::new(filter(steps, contents), mode, area).into(),
        Under::Mask(area) => {
            ShaderMaskLayer::new(ramp(area, Color::BLACK), BlendMode::DstIn, area).into()
        }
    }
}

fn filter(steps: Steps, contents: &Contents) -> ImageFilter {
    let length = FilterLength::new;
    let mut steps: Vec<_> = (steps.into_iter().flatten())
        .map(|step| match step {
            Step::Blur(sigma, edges) => {
                ImageFilter::blur_with_tile_mode(length(sigma), length(sigma), edges)
            }
            Step::Grow(radius) => ImageFilter::dilate(length(radius)),
            Step::Shrink(radius) => ImageFilter::erode(length(radius)),
            Step::Hue(degrees) => {
                ImageFilter::matrix(ColorMatrix::hue_rotate(FilterAmount::new(degrees as f32)))
            }
            Step::Table => ImageFilter::ColorLut(contents.table.clone()),
        })
        .collect();
    if steps.len() == 1 {
        steps.remove(0)
    } else {
        ImageFilter::Compose(steps)
    }
}

/// From `color` at the first corner of `area` to nothing at the last.
fn ramp(area: Rect<f64>, color: Color) -> Shader {
    let corner = |x, y| Offset::new(x, y);
    Shader::linear_gradient(
        corner(area.left(), area.top()),
        corner(area.right(), area.bottom()),
        [color, Color::TRANSPARENT],
        TileMode::Clamp,
    )
}

fn star(area: Rect<f64>) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(area.left(), area.bottom()));
    path.line_to(Point::new(area.center().x, area.top()));
    path.line_to(Point::new(area.right(), area.bottom()));
    path.line_to(Point::new(area.left(), area.center().y));
    path.line_to(Point::new(area.right(), area.center().y));
    path.close();
    path
}

/// A slanted area with a slanted hole.
fn land(area: Rect<f64>) -> AreaMesh {
    let slanted = |by: f64| {
        let part = area.inflate(-by, -by);
        [
            [part.left(), part.center().y],
            [part.center().x, part.top()],
            [part.right(), part.center().y],
            [part.center().x, part.bottom()],
        ]
        .map(|at| at.map(|along| along as f32))
    };
    let hole = area.width().min(area.height()) / 4.0;
    let mut land = AreaMesh::builder();
    land.area(&[slanted(0.0), slanted(hole)])
        .expect("two rings of finite points");
    land.finish()
}

fn draw(canvas: &mut Canvas, ink: Ink, contents: &Contents) {
    let Ink {
        shape,
        area,
        color,
        mode,
    } = ink;
    let fill = Paint::fill(color).with_blend_mode(mode);
    let stroke = Paint::stroke(color, 2.5).with_blend_mode(mode);
    let centre = Offset::new(area.center().x, area.center().y);
    match shape {
        Shape::Rect => canvas.draw_rect(area, &fill),
        Shape::Rounded => canvas.draw_rrect(RRect::from_rect_circular(area, 5.0), &fill),
        Shape::Oval => canvas.draw_oval(area, &fill),
        Shape::Outline => canvas.draw_rrect(RRect::from_rect_circular(area, 5.0), &stroke),
        Shape::Star => canvas.draw_path(&star(area), &fill),
        Shape::Wave => {
            let mut path = Path::new();
            path.move_to(Point::new(area.left(), area.center().y));
            path.cubic_to(
                Point::new(area.center().x, area.top()),
                Point::new(area.center().x, area.bottom()),
                Point::new(area.right(), area.center().y),
            );
            canvas.draw_path(&path, &stroke);
        }
        Shape::Shadow => canvas.draw_box_shadow(
            RRect::from_rect_circular(area, 4.0),
            BoxShadowSide::Outer,
            Offset::new(1.0, 2.0),
            BlurSigma::try_new(2.5).expect("a finite blur"),
            color,
        ),
        Shape::Ramp => canvas.draw_rect(area, &fill.with_shader(ramp(area, color))),
        Shape::Rings => {
            let stops = [color, Color::WHITE];
            let rings = Shader::radial_gradient(centre, 9.0, stops, TileMode::Mirror, None, None);
            canvas.draw_rrect(
                RRect::from_rect_circular(area, 5.0),
                &fill.with_shader(rings),
            );
        }
        Shape::Picture => canvas.draw_image(contents.image.clone(), area, Some(&fill)),
        Shape::Words => canvas.draw_paragraph(&contents.words, area.min.into(), color),
        Shape::Faded => {
            canvas.save_layer(Some(area), &fill);
            canvas.draw_rect(area, &Paint::fill(color));
            canvas.draw_oval(area, &Paint::fill(Color::WHITE));
            canvas.restore();
        }
        Shape::Hollow => canvas.draw_box_shadow(
            RRect::from_rect_circular(area, 4.0),
            BoxShadowSide::inset(1.0),
            Offset::new(1.0, 2.0),
            BlurSigma::try_new(2.5).expect("a finite blur"),
            color,
        ),
        Shape::Slice => canvas.draw_arc(area, 0.4, 4.1, true, &fill),
        Shape::Soft => canvas.draw_rrect(
            RRect::from_rect_circular(area, 5.0),
            &fill
                .with_mask_filter(MaskFilter::blur(BlurStyle::Normal, 2.0).expect("a finite blur")),
        ),
        // It has no blend mode: it covers what is under it.
        Shape::Land => canvas.draw_area_mesh(&land(area), color),
        // It has no blend mode either: a colour one sees through is that of the glyphs.
        Shape::Street => {
            let words = &contents.words;
            let (wide, tall) = (words.size().width + 8.0, words.size().height);
            let line = [(0.0, 0.0), (0.4, 0.5), (1.0, 0.7)]
                .map(|(x, y)| area.min + Offset::new(x * wide, y * wide / 2.0));
            let (street, at) =
                (words.along(&line, 2.0, tall / 2.0)).expect("a line longer than it");
            canvas.draw_paragraph(
                &Arc::new(street.halo(1.5).expect("a width")),
                at,
                Color::WHITE,
            );
            canvas.draw_paragraph(&Arc::new(street), at, color);
        }
        Shape::Turned => {
            canvas.save();
            canvas.clip_rrect(RRect::from_rect_circular(area, 6.0));
            canvas.translate(centre.dx, centre.dy);
            canvas.rotate(0.5);
            canvas.translate(-centre.dx, -centre.dy);
            canvas.draw_rect(area, &fill);
            canvas.restore();
        }
    }
}

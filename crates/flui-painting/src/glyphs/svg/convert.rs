//! One glyph of a document converted into canvas operations: the subset
//! ADR-0476 §2 names, every bound checked before the work it bounds.
//!
//! The glyph element renders as a `<use>` of it would from the document's
//! `<defs>` (the OpenType `SVG ` table's rule): its ancestors lend it nothing
//! but the root's `viewBox`. Only it and what it references are walked.
//! Elements the format restricts (`text`, `foreignObject`, `switch`,
//! `script`, `a`, `view`) are not rendered, as the format asks; `desc`,
//! `title` and `metadata` are ignored; an element outside the subset refuses
//! the glyph.

use std::sync::Arc;

use kurbo::PathEl;
use roxmltree::{Document, Node, NodeId, ParsingOptions};
use rustc_hash::FxHashMap;
use zeno::{Point, Verb};

use super::{
    GlyphRect, MAX_SVG_ATTRIBUTE_MARKS, MAX_SVG_CLIP_SHAPES, MAX_SVG_COORD, MAX_SVG_DEPTH,
    MAX_SVG_GLYPH_OPS, MAX_SVG_GLYPH_SEGMENTS, MAX_SVG_NODES, MAX_SVG_TAG_OPENERS,
    MAX_SVG_USE_DEPTH, MAX_SVG_VISITS, SvgColor, SvgFeature, SvgGlyph, SvgGlyphRefusal,
    SvgGradient, SvgGradientShape, SvgOp, SvgPaint, SvgPath, SvgPen, SvgShape, SvgSpread, SvgStop,
};
use crate::glyphs::colr::{Affine2d, MAX_COLR_CLIPS, MAX_COLR_LAYERS};
use crate::paint::{SvgPathError, read_curves};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// The cubic control-point distance that draws a quarter ellipse.
const KAPPA: f32 = 0.552_284_8;

/// The groups one glyph may nest: the canvas's layers past its root.
const MAX_SVG_GROUPS: usize = MAX_COLR_LAYERS - 1;

/// Presentation properties of the subset, as attributes or in `style`.
const PRESENTATION: &[&str] = &[
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linejoin",
    "stroke-linecap",
    "stroke-miterlimit",
    "stroke-dasharray",
    "clip-rule",
    "clip-path",
    "opacity",
    "display",
];

/// Elements the format restricts, which are not rendered.
const NOT_RENDERED: &[&str] = &[
    "text",
    "font",
    "foreignObject",
    "switch",
    "script",
    "a",
    "view",
    "desc",
    "title",
    "metadata",
];

type Converted<T> = Result<T, SvgGlyphRefusal>;

const MALFORMED: SvgGlyphRefusal = SvgGlyphRefusal::Malformed;
const TOO_COMPLEX: SvgGlyphRefusal = SvgGlyphRefusal::TooComplex;

const fn unsupported(feature: SvgFeature) -> SvgGlyphRefusal {
    SvgGlyphRefusal::Unsupported(feature)
}

/// Glyph `glyph_id` of `text`, a document of a face of `upem` units per em.
pub(super) fn convert(text: &str, glyph_id: u16, upem: u16) -> Converted<SvgGlyph> {
    // What the parser reserves for before its node bound applies.
    let marks = |mark: u8| text.bytes().filter(|byte| *byte == mark).count();
    if marks(b'<') > MAX_SVG_TAG_OPENERS || marks(b'=') > MAX_SVG_ATTRIBUTE_MARKS {
        return Err(TOO_COMPLEX);
    }
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_SVG_NODES,
        ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(text, options).map_err(|error| match error {
        roxmltree::Error::NodesLimitReached => TOO_COMPLEX,
        _ => MALFORMED,
    })?;
    let root = document.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG_NS) {
        return Err(MALFORMED);
    }
    let mut ids = Ids::new();
    for node in document.descendants().filter(Node::is_element) {
        // A style sheet styles any element by its class: the document is
        // outside the subset, whichever glyph is asked.
        if is_svg(node, "style") {
            return Err(unsupported(SvgFeature::Element));
        }
        if let Some(id) = node.attribute("id") {
            ids.entry(id).or_insert(node);
        }
    }
    let glyph = *ids
        .get(format!("glyph{glyph_id}").as_str())
        .ok_or(MALFORMED)?;
    let viewport = f32::from(upem.max(1));
    let mut converter = Converter {
        ids,
        viewport,
        ops: Vec::new(),
        segments: 0,
        visits: 0,
        depth: 0,
        clip_shapes: 0,
        clips: Vec::new(),
        groups: 0,
        max_groups: 0,
        ink: GlyphRect::EMPTY,
        reads_current_color: false,
        references: Vec::new(),
        paths: FxHashMap::default(),
    };
    let to_glyph = root_transform(root, viewport)?;
    if glyph == root {
        // The root as the glyph element: visited, at depth 1.
        converter.visit()?;
        converter.depth = 1;
        converter.container(
            root,
            to_glyph,
            &InheritedPresentation::default(),
            ROOT_GEOMETRY,
        )?;
    } else {
        converter.element(glyph, to_glyph, &InheritedPresentation::default())?;
    }
    let Converter {
        ops,
        clip_shapes,
        ink,
        max_groups,
        reads_current_color,
        ..
    } = converter;
    // A clip shape is a pass, counted where its clip was pushed; a group's
    // layer and its composite are one each.
    let passes = ops.iter().fold(clip_shapes, |passes, op| match op {
        SvgOp::Draw { .. } | SvgOp::PushGroup { .. } | SvgOp::PopGroup => passes + 1,
        SvgOp::PushClip(_) | SvgOp::PopClip => passes,
    });
    Ok(SvgGlyph {
        ops: ops.into_boxed_slice(),
        ink: ink.is_valid().then_some(ink),
        groups: max_groups,
        passes,
        reads_current_color,
    })
}

/// The document's elements by `id`, the first of an id kept. The ids are
/// the font's, so the table keeps std's keyed hash: a document of ids that
/// collide under a fixed hash would make each insert and lookup walk one
/// chain.
#[expect(
    clippy::disallowed_types,
    reason = "keys a font supplies keep SipHash against crafted collisions"
)]
type Ids<'a, 'input> = std::collections::HashMap<&'a str, Node<'a, 'input>>;

/// The root's attributes a glyph that is the root reads beside the
/// presentation properties: its viewport, which [`root_transform`] reads.
const ROOT_GEOMETRY: &[&str] = &[
    "viewBox",
    "preserveAspectRatio",
    "width",
    "height",
    "x",
    "y",
];

/// The root's `viewBox` mapped onto its viewport, the em square unless the
/// root sizes it, centred and scaled uniformly to fit (SVG's default
/// `preserveAspectRatio`); the identity without one.
fn root_transform(root: Node<'_, '_>, em: f32) -> Converted<Affine2d> {
    let Some(view_box) = root.attribute("viewBox") else {
        return Ok(Affine2d::IDENTITY);
    };
    if root
        .attribute("preserveAspectRatio")
        .is_some_and(|value| value.trim() != "xMidYMid meet" && value.trim() != "xMidYMid")
    {
        return Err(unsupported(SvgFeature::Attribute));
    }
    let view_box: svgtypes::ViewBox = view_box.parse().map_err(|_| MALFORMED)?;
    let [x, y, w, h] = [view_box.x, view_box.y, view_box.w, view_box.h].map(narrow);
    let (x, y, w, h) = (x?, y?, w?, h?);
    if w <= 0.0 || h <= 0.0 {
        return Err(MALFORMED);
    }
    let width = root.attribute("width").map_or(Ok(em), length)?;
    let height = root.attribute("height").map_or(Ok(em), length)?;
    let scale = (width / w).min(height / h);
    let dx = (width - w * scale) / 2.0 - x * scale;
    let dy = (height - h * scale) / 2.0 - y * scale;
    let affine = Affine2d::scale_translate(scale, scale, dx, dy);
    finite_affine(affine)
}

/// What an element inherits of its ancestors' presentation.
#[derive(Clone, Debug)]
struct InheritedPresentation<'a> {
    fill: PaintSpec<'a>,
    fill_opacity: f32,
    fill_rule: zeno::Fill,
    stroke: PaintSpec<'a>,
    stroke_opacity: f32,
    stroke_width: f32,
    join: zeno::Join,
    cap: zeno::Cap,
    miter_limit: f32,
    clip_rule: zeno::Fill,
}

impl Default for InheritedPresentation<'_> {
    fn default() -> Self {
        Self {
            fill: PaintSpec::Color(SvgColor::Rgba([0, 0, 0, 255])),
            fill_opacity: 1.0,
            fill_rule: zeno::Fill::NonZero,
            stroke: PaintSpec::None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            join: zeno::Join::Miter,
            cap: zeno::Cap::Butt,
            miter_limit: 4.0,
            clip_rule: zeno::Fill::NonZero,
        }
    }
}

/// A paint as written: resolved against the shape that draws it.
#[derive(Clone, Copy, Debug)]
enum PaintSpec<'a> {
    None,
    Color(SvgColor),
    /// A gradient by id, and the colour to paint where it is missing.
    Reference(&'a str, Option<SvgColor>),
}

/// What an element sets for itself alone.
#[derive(Clone, Copy, Debug)]
struct Local<'a> {
    transform: Affine2d,
    opacity: f32,
    clip: Option<&'a str>,
    hidden: bool,
}

/// One element's properties, attributes first and its `style` after, so a
/// later one wins.
struct Properties<'a> {
    pairs: Vec<(&'a str, &'a str)>,
    transform: Option<&'a str>,
}

/// The attributes `node` may carry: its `geometry`, the presentation
/// properties, `transform`, `href`, and those that change nothing (`id`,
/// `class`, `version`, `data-*`, attributes of other namespaces). Any other
/// refuses the glyph.
fn properties<'a>(node: Node<'a, '_>, geometry: &[&str]) -> Converted<Properties<'a>> {
    let mut pairs = Vec::new();
    let mut style = None;
    let mut transform = None;
    for attribute in node.attributes() {
        // `xlink:href` is read where a reference is; `xml:space` and the
        // attributes of other vocabularies change nothing.
        if attribute.namespace().is_some() {
            continue;
        }
        let name = attribute.name();
        let value = attribute.value();
        if geometry.contains(&name)
            || matches!(name, "id" | "class" | "version" | "baseProfile" | "href")
            || name.starts_with("data-")
        {
            continue;
        }
        if PRESENTATION.contains(&name) {
            pairs.push((name, value));
        } else if name == "style" {
            style = Some(value);
        } else if name == "transform" {
            transform = Some(value);
        } else {
            return Err(unsupported(SvgFeature::Attribute));
        }
    }
    if let Some(style) = style {
        for declaration in style.split(';') {
            let declaration = declaration.trim();
            if declaration.is_empty() {
                continue;
            }
            let (name, value) = declaration.split_once(':').ok_or(MALFORMED)?;
            let (name, value) = (name.trim(), value.trim());
            if !PRESENTATION.contains(&name) || value.contains('!') {
                return Err(unsupported(SvgFeature::Attribute));
            }
            pairs.push((name, value));
        }
    }
    Ok(Properties { pairs, transform })
}

impl<'a> Properties<'a> {
    /// The properties applied over `parent`: what `node`'s children inherit,
    /// and what it sets for itself.
    fn apply(
        &self,
        parent: &InheritedPresentation<'a>,
    ) -> Converted<(InheritedPresentation<'a>, Local<'a>)> {
        let mut inherited_presentation = parent.clone();
        let mut local = Local {
            transform: Affine2d::IDENTITY,
            opacity: 1.0,
            clip: None,
            hidden: false,
        };
        if let Some(transform) = self.transform {
            local.transform = transform_of(transform)?;
        }
        for &(name, value) in &self.pairs {
            if value == "inherit" {
                // The parent's value is already in place; `opacity` and
                // `clip-path` are not inherited, so theirs stay unset.
                continue;
            }
            match name {
                "fill" => inherited_presentation.fill = paint(value)?,
                "stroke" => inherited_presentation.stroke = paint(value)?,
                "fill-opacity" => inherited_presentation.fill_opacity = opacity(value)?,
                "stroke-opacity" => inherited_presentation.stroke_opacity = opacity(value)?,
                "opacity" => local.opacity = opacity(value)?,
                "fill-rule" => inherited_presentation.fill_rule = fill_rule(value)?,
                "clip-rule" => inherited_presentation.clip_rule = fill_rule(value)?,
                "stroke-width" => inherited_presentation.stroke_width = length(value)?,
                "stroke-miterlimit" => inherited_presentation.miter_limit = number(value)?.max(1.0),
                "stroke-linejoin" => {
                    inherited_presentation.join = match value {
                        "miter" => zeno::Join::Miter,
                        "round" => zeno::Join::Round,
                        "bevel" => zeno::Join::Bevel,
                        _ => return Err(unsupported(SvgFeature::Value)),
                    };
                }
                "stroke-linecap" => {
                    inherited_presentation.cap = match value {
                        "butt" => zeno::Cap::Butt,
                        "round" => zeno::Cap::Round,
                        "square" => zeno::Cap::Square,
                        _ => return Err(unsupported(SvgFeature::Value)),
                    };
                }
                // Dashes are outside the subset; `none` draws none.
                "stroke-dasharray" if value == "none" => {}
                "stroke-dasharray" => return Err(unsupported(SvgFeature::Value)),
                "clip-path" if value == "none" => local.clip = None,
                "clip-path" => local.clip = Some(local_reference(value)?),
                "display" => local.hidden = value == "none",
                _ => return Err(unsupported(SvgFeature::Attribute)),
            }
        }
        Ok((inherited_presentation, local))
    }
}

/// The conversion of one glyph: the operations so far and the bounds they
/// are held to.
struct Converter<'a, 'input> {
    ids: Ids<'a, 'input>,
    /// The em square, the viewport percentages of user-space units read.
    viewport: f32,
    ops: Vec<SvgOp>,
    segments: usize,
    /// The nodes the walk entered, at most [`MAX_SVG_VISITS`].
    visits: usize,
    /// The elements the walk is inside, at most [`MAX_SVG_DEPTH`].
    depth: usize,
    /// The shapes the clips pushed so far hold, at most
    /// [`MAX_SVG_CLIP_SHAPES`].
    clip_shapes: usize,
    /// The boxes of the clips in force, in glyph space, outermost first.
    clips: Vec<GlyphRect>,
    groups: usize,
    max_groups: usize,
    ink: GlyphRect,
    reads_current_color: bool,
    /// The elements `<use>` and gradient references are inside, to refuse a
    /// cycle and a chain past [`MAX_SVG_USE_DEPTH`].
    references: Vec<NodeId>,
    /// Paths by element: a `<use>` of a shape draws the path it built.
    paths: FxHashMap<NodeId, Arc<SvgPath>>,
}

impl<'a, 'input> Converter<'a, 'input> {
    fn push(&mut self, op: SvgOp) -> Converted<()> {
        if self.ops.len() >= MAX_SVG_GLYPH_OPS {
            return Err(TOO_COMPLEX);
        }
        self.ops.push(op);
        Ok(())
    }

    /// Counts `path`'s segments against [`MAX_SVG_GLYPH_SEGMENTS`] and
    /// returns its box in glyph space under `to_glyph`, which must lie
    /// within [`MAX_SVG_COORD`] of the origin.
    fn admit_path(&mut self, path: &SvgPath, to_glyph: Affine2d) -> Converted<Option<GlyphRect>> {
        self.segments = self.segments.saturating_add(path.verbs.len());
        if self.segments > MAX_SVG_GLYPH_SEGMENTS {
            return Err(TOO_COMPLEX);
        }
        let Some(local) = path.bounds() else {
            return Ok(None);
        };
        let glyph = local.mapped(to_glyph);
        if ![glyph.min_x, glyph.min_y, glyph.max_x, glyph.max_y]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_SVG_COORD)
        {
            return Err(MALFORMED);
        }
        Ok(Some(glyph))
    }

    /// Counts one node the walk enters against [`MAX_SVG_VISITS`].
    fn visit(&mut self) -> Converted<()> {
        if self.visits >= MAX_SVG_VISITS {
            return Err(TOO_COMPLEX);
        }
        self.visits += 1;
        Ok(())
    }

    /// `node` rendered under `to_glyph` with what it inherits, one level
    /// below the element the walk is inside.
    fn element(
        &mut self,
        node: Node<'a, 'input>,
        to_glyph: Affine2d,
        parent: &InheritedPresentation<'a>,
    ) -> Converted<()> {
        self.visit()?;
        if !node.is_element() || node.tag_name().namespace() != Some(SVG_NS) {
            // Text, comments and elements of other vocabularies render
            // nothing.
            return Ok(());
        }
        if self.depth >= MAX_SVG_DEPTH {
            return Err(TOO_COMPLEX);
        }
        self.depth += 1;
        let rendered = self.rendered(node, to_glyph, parent);
        self.depth -= 1;
        rendered
    }

    /// The element `node` rendered by its kind.
    fn rendered(
        &mut self,
        node: Node<'a, 'input>,
        to_glyph: Affine2d,
        parent: &InheritedPresentation<'a>,
    ) -> Converted<()> {
        let name = node.tag_name().name();
        match name {
            "g" => self.container(node, to_glyph, parent, &[]),
            "use" => self.use_element(node, to_glyph, parent),
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                self.shape(node, to_glyph, parent)
            }
            // Definitions draw only where referenced.
            "defs" | "linearGradient" | "radialGradient" | "clipPath" => Ok(()),
            _ if NOT_RENDERED.contains(&name) => Ok(()),
            _ => Err(unsupported(SvgFeature::Element)),
        }
    }

    /// A container: its children inside its clip and its group.
    fn container(
        &mut self,
        node: Node<'a, 'input>,
        to_glyph: Affine2d,
        parent: &InheritedPresentation<'a>,
        geometry: &[&str],
    ) -> Converted<()> {
        let (inherited_presentation, local) = properties(node, geometry)?.apply(parent)?;
        if local.hidden || local.opacity <= 0.0 {
            return Ok(());
        }
        let to_glyph = finite_affine(to_glyph.then(local.transform))?;
        self.scoped(local, to_glyph, None, |this| {
            for child in node.children() {
                this.element(child, to_glyph, &inherited_presentation)?;
            }
            Ok(())
        })
    }

    /// Runs `body` inside `local`'s clip (whose `objectBoundingBox` units
    /// read `bbox`, a shape's own box) and, below full opacity, its group.
    fn scoped(
        &mut self,
        local: Local<'a>,
        to_glyph: Affine2d,
        bbox: Option<GlyphRect>,
        body: impl FnOnce(&mut Self) -> Converted<()>,
    ) -> Converted<()> {
        let clipped = match local.clip {
            Some(id) => {
                self.push_clip(id, to_glyph, bbox)?;
                true
            }
            None => false,
        };
        let grouped = local.opacity < 1.0;
        if grouped {
            if self.groups >= MAX_SVG_GROUPS {
                return Err(TOO_COMPLEX);
            }
            self.groups += 1;
            self.max_groups = self.max_groups.max(self.groups);
            self.push(SvgOp::PushGroup {
                opacity: local.opacity,
            })?;
        }
        body(self)?;
        if grouped {
            self.groups -= 1;
            self.push(SvgOp::PopGroup)?;
        }
        if clipped {
            self.clips.pop();
            self.push(SvgOp::PopClip)?;
        }
        Ok(())
    }

    /// Follows a reference to `target` from inside the references so far,
    /// refusing a cycle and a chain past [`MAX_SVG_USE_DEPTH`].
    fn enter_reference(&mut self, target: Node<'a, 'input>) -> Converted<()> {
        if self.references.contains(&target.id()) {
            return Err(MALFORMED);
        }
        if self.references.len() >= MAX_SVG_USE_DEPTH {
            return Err(TOO_COMPLEX);
        }
        self.references.push(target.id());
        Ok(())
    }

    fn referenced(&self, id: &str) -> Converted<Node<'a, 'input>> {
        self.ids.get(id).copied().ok_or(MALFORMED)
    }

    /// A `<use>`: its target rendered as its child, moved by `x` and `y`.
    fn use_element(
        &mut self,
        node: Node<'a, 'input>,
        to_glyph: Affine2d,
        parent: &InheritedPresentation<'a>,
    ) -> Converted<()> {
        let (inherited_presentation, local) =
            properties(node, &["x", "y", "width", "height"])?.apply(parent)?;
        if local.hidden || local.opacity <= 0.0 {
            return Ok(());
        }
        let target = self.referenced(href(node)?)?;
        if !is_svg(target, "g") && !is_shape(target) && !is_svg(target, "use") {
            return Err(unsupported(SvgFeature::Element));
        }
        let x = node.attribute("x").map_or(Ok(0.0), length)?;
        let y = node.attribute("y").map_or(Ok(0.0), length)?;
        let to_glyph = finite_affine(
            to_glyph
                .then(local.transform)
                .then(Affine2d::scale_translate(1.0, 1.0, x, y)),
        )?;
        self.scoped(local, to_glyph, None, |this| {
            this.enter_reference(target)?;
            this.element(target, to_glyph, &inherited_presentation)?;
            this.references.pop();
            Ok(())
        })
    }

    /// A basic shape: its fill, then its stroke.
    fn shape(
        &mut self,
        node: Node<'a, 'input>,
        to_glyph: Affine2d,
        parent: &InheritedPresentation<'a>,
    ) -> Converted<()> {
        let (inherited_presentation, local) =
            properties(node, shape_geometry(node))?.apply(parent)?;
        if local.hidden || local.opacity <= 0.0 {
            return Ok(());
        }
        let Some(path) = self.path(node)? else {
            return Ok(());
        };
        let to_glyph = finite_affine(to_glyph.then(local.transform))?;
        let bbox = tight_bounds(&path);
        let fill = !matches!(inherited_presentation.fill, PaintSpec::None);
        let stroke = !matches!(inherited_presentation.stroke, PaintSpec::None)
            && inherited_presentation.stroke_width > 0.0;
        // One paint takes the element's opacity itself; a fill and a stroke
        // that overlap are composited as one group.
        let fold = !(fill && stroke);
        let mut scope = local;
        let paint_opacity = if fold {
            scope.opacity = 1.0;
            local.opacity
        } else {
            1.0
        };
        self.scoped(scope, to_glyph, bbox, |this| {
            if fill {
                let pen = SvgPen::Fill(inherited_presentation.fill_rule);
                let opacity = inherited_presentation.fill_opacity * paint_opacity;
                this.draw(
                    &path,
                    to_glyph,
                    pen,
                    inherited_presentation.fill,
                    opacity,
                    bbox,
                )?;
            }
            if stroke {
                let pen = SvgPen::Stroke {
                    width: inherited_presentation.stroke_width,
                    join: inherited_presentation.join,
                    cap: inherited_presentation.cap,
                    miter_limit: inherited_presentation.miter_limit,
                };
                let opacity = inherited_presentation.stroke_opacity * paint_opacity;
                this.draw(
                    &path,
                    to_glyph,
                    pen,
                    inherited_presentation.stroke,
                    opacity,
                    bbox,
                )?;
            }
            Ok(())
        })
    }

    fn draw(
        &mut self,
        path: &Arc<SvgPath>,
        to_glyph: Affine2d,
        pen: SvgPen,
        paint: PaintSpec<'a>,
        opacity: f32,
        bbox: Option<GlyphRect>,
    ) -> Converted<()> {
        let Some((paint, paint_opacity)) = self.resolve_paint(paint, bbox)? else {
            return Ok(());
        };
        let opacity = opacity * paint_opacity;
        if opacity <= 0.0 {
            return Ok(());
        }
        let glyph_box = self.admit_path(path, to_glyph)?;
        if let Some(local) = path.bounds() {
            let reach = match pen {
                SvgPen::Fill(_) => 0.0,
                SvgPen::Stroke {
                    width,
                    join,
                    cap,
                    miter_limit,
                } => {
                    let join = if join == zeno::Join::Miter {
                        miter_limit
                    } else {
                        1.0
                    };
                    let cap = if cap == zeno::Cap::Square {
                        std::f32::consts::SQRT_2
                    } else {
                        1.0
                    };
                    width / 2.0 * join.max(cap)
                }
            };
            let mut ink = local.outset(reach).mapped(to_glyph);
            if let Some(clip) = self.clips.last() {
                ink = ink.intersect(*clip);
            }
            if ink.is_valid() && glyph_box.is_some() {
                self.ink = self.ink.union(ink);
            }
        }
        self.reads_current_color |= paint.reads_current_color();
        self.push(SvgOp::Draw {
            shape: SvgShape {
                path: Arc::clone(path),
                to_glyph,
                pen,
            },
            paint,
            opacity,
        })
    }

    /// The path `node` draws, built once per element; `None` for a shape
    /// that draws nothing (a rectangle without area, a circle without
    /// radius).
    fn path(&mut self, node: Node<'a, 'input>) -> Converted<Option<Arc<SvgPath>>> {
        if let Some(path) = self.paths.get(&node.id()) {
            return Ok(Some(Arc::clone(path)));
        }
        let Some(path) = build_path(node, self.viewport)? else {
            return Ok(None);
        };
        let path = Arc::new(path);
        self.paths.insert(node.id(), Arc::clone(&path));
        Ok(Some(path))
    }

    /// Pushes the clip `id` names under `to_glyph`, its `objectBoundingBox`
    /// units reading `bbox`.
    fn push_clip(
        &mut self,
        id: &str,
        to_glyph: Affine2d,
        bbox: Option<GlyphRect>,
    ) -> Converted<()> {
        if self.clips.len() >= MAX_COLR_CLIPS {
            return Err(TOO_COMPLEX);
        }
        let clip = self.referenced(id)?;
        if !is_svg(clip, "clipPath") {
            return Err(unsupported(SvgFeature::Element));
        }
        let (inherited_presentation, local) =
            properties(clip, &["clipPathUnits"])?.apply(&InheritedPresentation::default())?;
        if local.clip.is_some() || local.opacity < 1.0 {
            return Err(unsupported(SvgFeature::Attribute));
        }
        let units = match clip.attribute("clipPathUnits") {
            None | Some("userSpaceOnUse") => Affine2d::IDENTITY,
            Some("objectBoundingBox") => {
                let bbox = bbox.ok_or(unsupported(SvgFeature::Value))?;
                bbox_units(bbox)
            }
            Some(_) => return Err(MALFORMED),
        };
        let clip_space = finite_affine(to_glyph.then(units).then(local.transform))?;
        let mut shapes = Vec::new();
        let mut area = GlyphRect::EMPTY;
        for child in clip.children() {
            self.visit()?;
            if !child.is_element() || child.tag_name().namespace() != Some(SVG_NS) {
                continue;
            }
            let name = child.tag_name().name();
            if NOT_RENDERED.contains(&name) {
                continue;
            }
            if self.clip_shapes >= MAX_SVG_CLIP_SHAPES {
                return Err(TOO_COMPLEX);
            }
            self.clip_shapes += 1;
            let (shape_node, to_shape, child_inherited) = if name == "use" {
                let (used, used_local) = properties(child, &["x", "y", "width", "height"])?
                    .apply(&inherited_presentation)?;
                if used_local.hidden {
                    continue;
                }
                if used_local.clip.is_some() || used_local.opacity < 1.0 {
                    return Err(unsupported(SvgFeature::Attribute));
                }
                let target = self.referenced(href(child)?)?;
                if !is_shape(target) {
                    return Err(unsupported(SvgFeature::Element));
                }
                let x = child.attribute("x").map_or(Ok(0.0), length)?;
                let y = child.attribute("y").map_or(Ok(0.0), length)?;
                let placed = clip_space
                    .then(used_local.transform)
                    .then(Affine2d::scale_translate(1.0, 1.0, x, y));
                (target, placed, used)
            } else if is_shape(child) {
                (child, clip_space, inherited_presentation.clone())
            } else {
                return Err(unsupported(SvgFeature::Element));
            };
            let (shape_inherited, shape_local) =
                properties(shape_node, shape_geometry(shape_node))?.apply(&child_inherited)?;
            if shape_local.hidden {
                continue;
            }
            if shape_local.clip.is_some() {
                return Err(unsupported(SvgFeature::Attribute));
            }
            let Some(path) = self.path(shape_node)? else {
                continue;
            };
            let to_shape = finite_affine(to_shape.then(shape_local.transform))?;
            if let Some(glyph_box) = self.admit_path(&path, to_shape)? {
                area = area.union(glyph_box);
            }
            shapes.push(SvgShape {
                path,
                to_glyph: to_shape,
                pen: SvgPen::Fill(shape_inherited.clip_rule),
            });
        }
        let area = match self.clips.last() {
            Some(outer) => area.intersect(*outer),
            None => area,
        };
        self.clips.push(area);
        self.push(SvgOp::PushClip(shapes.into_boxed_slice()))
    }

    /// `paint` for a shape whose own box is `bbox`, and the opacity it
    /// multiplies the shape's by; `None` where it paints nothing.
    fn resolve_paint(
        &mut self,
        paint: PaintSpec<'a>,
        bbox: Option<GlyphRect>,
    ) -> Converted<Option<(SvgPaint, f32)>> {
        match paint {
            PaintSpec::None => Ok(None),
            PaintSpec::Color(color) => Ok(Some((SvgPaint::Color(color), 1.0))),
            PaintSpec::Reference(id, fallback) => match self.ids.get(id).copied() {
                None => Ok(fallback.map(|color| (SvgPaint::Color(color), 1.0))),
                Some(node) => self.gradient(node, bbox),
            },
        }
    }

    /// The gradient `node` names, followed through its `href` chain for the
    /// attributes and stops it does not set itself.
    fn gradient(
        &mut self,
        node: Node<'a, 'input>,
        bbox: Option<GlyphRect>,
    ) -> Converted<Option<(SvgPaint, f32)>> {
        let linear = if is_svg(node, "linearGradient") {
            true
        } else if is_svg(node, "radialGradient") {
            false
        } else {
            return Err(unsupported(SvgFeature::Element));
        };
        let depth = self.references.len();
        let mut chain = vec![node];
        let mut at = node;
        loop {
            check_gradient_attributes(at)?;
            let Some(link) = href_of(at) else {
                break;
            };
            let next = self.referenced(link?)?;
            if !is_svg(next, "linearGradient") && !is_svg(next, "radialGradient") {
                return Err(unsupported(SvgFeature::Element));
            }
            self.enter_reference(at)?;
            if chain.contains(&next) {
                return Err(MALFORMED);
            }
            chain.push(next);
            at = next;
        }
        self.references.truncate(depth);
        let attribute = |name: &str| chain.iter().find_map(|node| node.attribute(name));
        let stops_of = chain
            .iter()
            .copied()
            .find(|node| node.children().any(|child| is_svg(child, "stop")))
            .unwrap_or(node);
        let stops = stops(stops_of)?;

        let bounding = match attribute("gradientUnits") {
            None | Some("objectBoundingBox") => true,
            Some("userSpaceOnUse") => false,
            Some(_) => return Err(MALFORMED),
        };
        let spread = match attribute("spreadMethod") {
            None | Some("pad") => SvgSpread::Pad,
            Some("reflect") => SvgSpread::Reflect,
            Some("repeat") => SvgSpread::Repeat,
            Some(_) => return Err(MALFORMED),
        };
        let units = if bounding {
            let Some(bbox) = bbox else {
                return Ok(None);
            };
            if bbox.max_x <= bbox.min_x || bbox.max_y <= bbox.min_y {
                // A box without area paints nothing in its units.
                return Ok(None);
            }
            bbox_units(bbox)
        } else {
            Affine2d::IDENTITY
        };
        let transform =
            attribute("gradientTransform").map_or(Ok(Affine2d::IDENTITY), transform_of)?;
        let to_local = finite_affine(units.then(transform))?;
        let viewport = self.viewport;
        // A coordinate: a fraction (or percentage) of the box in its units,
        // or a length in user space, where a percentage is of the viewport.
        let coordinate = |name: &str, default: f32| -> Converted<f32> {
            match attribute(name) {
                None => Ok(if bounding {
                    default
                } else {
                    default * viewport
                }),
                Some(value) if bounding => fraction(value),
                Some(value) => user_length(value, viewport),
            }
        };
        let shape = if linear {
            SvgGradientShape::Linear {
                x1: coordinate("x1", 0.0)?,
                y1: coordinate("y1", 0.0)?,
                x2: coordinate("x2", 1.0)?,
                y2: coordinate("y2", 0.0)?,
            }
        } else {
            let cx = coordinate("cx", 0.5)?;
            let cy = coordinate("cy", 0.5)?;
            SvgGradientShape::Radial {
                cx,
                cy,
                r: coordinate("r", 0.5)?,
                fx: attribute("fx").map_or(Ok(cx), |_| coordinate("fx", 0.5))?,
                fy: attribute("fy").map_or(Ok(cy), |_| coordinate("fy", 0.5))?,
                fr: coordinate("fr", 0.0)?,
            }
        };
        match stops.as_slice() {
            [] => Ok(None),
            [only] => Ok(Some((SvgPaint::Color(only.color), only.opacity))),
            _ => {
                let degenerate = match shape {
                    SvgGradientShape::Linear { x1, y1, x2, y2 } => x1 == x2 && y1 == y2,
                    SvgGradientShape::Radial { r, .. } => r <= 0.0,
                };
                if degenerate {
                    // SVG paints a gradient without extent in its last stop.
                    let last = stops[stops.len() - 1];
                    return Ok(Some((SvgPaint::Color(last.color), last.opacity)));
                }
                let gradient = SvgGradient {
                    shape,
                    stops: stops.into_boxed_slice(),
                    spread,
                    to_local,
                };
                Ok(Some((SvgPaint::Gradient(Arc::new(gradient)), 1.0)))
            }
        }
    }
}

/// The stops of `gradient`, offsets clamped to `0..=1` and to never fall
/// below the stop before.
fn stops(gradient: Node<'_, '_>) -> Converted<Vec<SvgStop>> {
    let mut stops: Vec<SvgStop> = Vec::new();
    for child in gradient.children() {
        if !child.is_element() || child.tag_name().namespace() != Some(SVG_NS) {
            continue;
        }
        if !is_svg(child, "stop") {
            if NOT_RENDERED.contains(&child.tag_name().name()) {
                continue;
            }
            return Err(unsupported(SvgFeature::Element));
        }
        let mut offset = 0.0;
        let mut color = SvgColor::Rgba([0, 0, 0, 255]);
        let mut stop_opacity = 1.0;
        let mut declarations: Vec<(&str, &str)> = Vec::new();
        for attribute in child.attributes() {
            if attribute.namespace().is_some() {
                continue;
            }
            match attribute.name() {
                "offset" => offset = fraction(attribute.value())?,
                name @ ("stop-color" | "stop-opacity") => {
                    declarations.push((name, attribute.value()));
                }
                "style" => {
                    for declaration in attribute.value().split(';') {
                        let declaration = declaration.trim();
                        if declaration.is_empty() {
                            continue;
                        }
                        let (name, value) = declaration.split_once(':').ok_or(MALFORMED)?;
                        match name.trim() {
                            name @ ("stop-color" | "stop-opacity") => {
                                declarations.push((name, value.trim()));
                            }
                            _ => return Err(unsupported(SvgFeature::Attribute)),
                        }
                    }
                }
                "id" | "class" => {}
                _ => return Err(unsupported(SvgFeature::Attribute)),
            }
        }
        for (name, value) in declarations {
            if name == "stop-color" {
                color = color_of(value)?;
            } else {
                stop_opacity = opacity(value)?;
            }
        }
        let floor = stops.last().map_or(0.0, |stop| stop.offset);
        stops.push(SvgStop {
            offset: offset.clamp(0.0, 1.0).max(floor),
            color,
            opacity: stop_opacity,
        });
    }
    Ok(stops)
}

/// Refuses an attribute a gradient of the subset does not read.
fn check_gradient_attributes(gradient: Node<'_, '_>) -> Converted<()> {
    for attribute in gradient.attributes() {
        if attribute.namespace().is_some() {
            continue;
        }
        let name = attribute.name();
        let known = matches!(
            name,
            "id" | "class"
                | "href"
                | "x1"
                | "y1"
                | "x2"
                | "y2"
                | "cx"
                | "cy"
                | "r"
                | "fx"
                | "fy"
                | "fr"
                | "gradientUnits"
                | "gradientTransform"
                | "spreadMethod"
        );
        if !known {
            return Err(unsupported(SvgFeature::Attribute));
        }
    }
    Ok(())
}

/// The box `bbox` as a unit square's image: `objectBoundingBox` units.
fn bbox_units(bbox: GlyphRect) -> Affine2d {
    Affine2d::scale_translate(
        bbox.max_x - bbox.min_x,
        bbox.max_y - bbox.min_y,
        bbox.min_x,
        bbox.min_y,
    )
}

fn is_svg(node: Node<'_, '_>, name: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == name
        && node.tag_name().namespace() == Some(SVG_NS)
}

fn is_shape(node: Node<'_, '_>) -> bool {
    node.is_element()
        && node.tag_name().namespace() == Some(SVG_NS)
        && matches!(
            node.tag_name().name(),
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
        )
}

/// The geometry attributes a basic shape reads.
fn shape_geometry(node: Node<'_, '_>) -> &'static [&'static str] {
    match node.tag_name().name() {
        "path" => &["d"],
        "rect" => &["x", "y", "width", "height", "rx", "ry"],
        "circle" => &["cx", "cy", "r"],
        "ellipse" => &["cx", "cy", "rx", "ry"],
        "line" => &["x1", "y1", "x2", "y2"],
        "polyline" | "polygon" => &["points"],
        _ => &[],
    }
}

/// The `href` (or `xlink:href`) of `node`, if it has one: the id of a local
/// reference, or the refusal of one outside the document.
fn href_of<'a>(node: Node<'a, '_>) -> Option<Converted<&'a str>> {
    let value = node
        .attribute("href")
        .or_else(|| node.attribute((XLINK_NS, "href")))?;
    Some(match value.trim().strip_prefix('#') {
        Some(id) if !id.is_empty() => Ok(id),
        _ => Err(unsupported(SvgFeature::Reference)),
    })
}

fn href<'a>(node: Node<'a, '_>) -> Converted<&'a str> {
    href_of(node).unwrap_or(Err(MALFORMED))
}

/// The id a `url(#id)` names; a `url()` outside the document is refused.
fn local_reference(value: &str) -> Converted<&str> {
    match svgtypes::FuncIRI::from_str(value) {
        Ok(iri) => Ok(iri.0),
        Err(_) if value.trim_start().starts_with("url(") => Err(unsupported(SvgFeature::Reference)),
        Err(_) => Err(MALFORMED),
    }
}

/// A `fill` or `stroke` value.
fn paint(value: &str) -> Converted<PaintSpec<'_>> {
    if value.trim_start().starts_with("var(") {
        return Ok(PaintSpec::Color(color_of(value)?));
    }
    // `svgtypes` reads only a `url(#id)`: one that names another file fails.
    let parsed = svgtypes::Paint::from_str(value).map_err(|_| {
        if value.trim_start().starts_with("url(") {
            unsupported(SvgFeature::Reference)
        } else {
            MALFORMED
        }
    })?;
    match parsed {
        svgtypes::Paint::None => Ok(PaintSpec::None),
        svgtypes::Paint::CurrentColor => Ok(PaintSpec::Color(SvgColor::CurrentColor)),
        svgtypes::Paint::Color(color) => Ok(PaintSpec::Color(rgba(color))),
        svgtypes::Paint::FuncIRI(id, fallback) => {
            let fallback = match fallback {
                None | Some(svgtypes::PaintFallback::None) => None,
                Some(svgtypes::PaintFallback::CurrentColor) => Some(SvgColor::CurrentColor),
                Some(svgtypes::PaintFallback::Color(color)) => Some(rgba(color)),
            };
            Ok(PaintSpec::Reference(id, fallback))
        }
        // `inherit` is handled before; `context-fill` and `context-stroke`
        // are deprecated in the format and outside the subset.
        _ => Err(unsupported(SvgFeature::Value)),
    }
}

/// A colour value: a colour, `currentColor`, or `var(--colorN[, fallback])`.
fn color_of(value: &str) -> Converted<SvgColor> {
    let value = value.trim();
    if value == "currentColor" {
        return Ok(SvgColor::CurrentColor);
    }
    if let Some(inner) = value.strip_prefix("var(") {
        let inner = inner.strip_suffix(')').ok_or(MALFORMED)?;
        let (name, fallback) = match inner.split_once(',') {
            Some((name, fallback)) => (name.trim(), Some(fallback.trim())),
            None => (inner.trim(), None),
        };
        let index = name
            .strip_prefix("--color")
            .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .ok_or(unsupported(SvgFeature::Value))?
            .parse::<u16>()
            .map_err(|_| unsupported(SvgFeature::Value))?;
        // An undefined variable without a fallback leaves the property at
        // its initial value, black.
        let fallback = match fallback {
            None => [0, 0, 0, 255],
            Some(fallback) => match color_of(fallback)? {
                SvgColor::Rgba(rgba) => rgba,
                _ => return Err(unsupported(SvgFeature::Value)),
            },
        };
        return Ok(SvgColor::Palette { index, fallback });
    }
    let color: svgtypes::Color = value.parse().map_err(|_| MALFORMED)?;
    Ok(rgba(color))
}

const fn rgba(color: svgtypes::Color) -> SvgColor {
    SvgColor::Rgba([color.red, color.green, color.blue, color.alpha])
}

fn fill_rule(value: &str) -> Converted<zeno::Fill> {
    match value {
        "nonzero" => Ok(zeno::Fill::NonZero),
        "evenodd" => Ok(zeno::Fill::EvenOdd),
        _ => Err(MALFORMED),
    }
}

/// `value` narrowed to a finite `f32`.
fn narrow(value: f64) -> Converted<f32> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a value past f32's range narrows to infinity, which is refused"
    )]
    let narrowed = value as f32;
    if narrowed.is_finite() {
        Ok(narrowed)
    } else {
        Err(MALFORMED)
    }
}

fn number(value: &str) -> Converted<f32> {
    let number: svgtypes::Number = value.parse().map_err(|_| MALFORMED)?;
    narrow(number.0)
}

/// An opacity: a number or a percentage, clamped to `0..=1`.
fn opacity(value: &str) -> Converted<f32> {
    let length: svgtypes::Length = value.parse().map_err(|_| MALFORMED)?;
    let value = narrow(length.number)?;
    match length.unit {
        svgtypes::LengthUnit::None => Ok(value.clamp(0.0, 1.0)),
        svgtypes::LengthUnit::Percent => Ok((value / 100.0).clamp(0.0, 1.0)),
        _ => Err(unsupported(SvgFeature::Value)),
    }
}

/// A fraction: a number, or a percentage of one.
fn fraction(value: &str) -> Converted<f32> {
    let length: svgtypes::Length = value.parse().map_err(|_| MALFORMED)?;
    let value = narrow(length.number)?;
    match length.unit {
        svgtypes::LengthUnit::None => Ok(value),
        svgtypes::LengthUnit::Percent => Ok(value / 100.0),
        _ => Err(unsupported(SvgFeature::Value)),
    }
}

/// A length in user units: a number or pixels. The format restricts `em`
/// and `ex`; the subset reads no other unit.
fn length(value: &str) -> Converted<f32> {
    let length: svgtypes::Length = value.parse().map_err(|_| MALFORMED)?;
    match length.unit {
        svgtypes::LengthUnit::None | svgtypes::LengthUnit::Px => narrow(length.number),
        _ => Err(unsupported(SvgFeature::Value)),
    }
}

/// A user-space length where a percentage is of `viewport`.
fn user_length(value: &str, viewport: f32) -> Converted<f32> {
    let length: svgtypes::Length = value.parse().map_err(|_| MALFORMED)?;
    let number = narrow(length.number)?;
    match length.unit {
        svgtypes::LengthUnit::None | svgtypes::LengthUnit::Px => Ok(number),
        svgtypes::LengthUnit::Percent => Ok(number / 100.0 * viewport),
        _ => Err(unsupported(SvgFeature::Value)),
    }
}

fn transform_of(value: &str) -> Converted<Affine2d> {
    let transform: svgtypes::Transform = value.parse().map_err(|_| MALFORMED)?;
    let [xx, yx, xy, yy, dx, dy] = [
        transform.a,
        transform.b,
        transform.c,
        transform.d,
        transform.e,
        transform.f,
    ]
    .map(narrow);
    Ok(Affine2d {
        xx: xx?,
        yx: yx?,
        xy: xy?,
        yy: yy?,
        dx: dx?,
        dy: dy?,
    })
}

/// `affine`, refused where a product of transforms left a coefficient
/// non-finite.
fn finite_affine(affine: Affine2d) -> Converted<Affine2d> {
    let Affine2d {
        xx,
        yx,
        xy,
        yy,
        dx,
        dy,
    } = affine;
    if [xx, yx, xy, yy, dx, dy].iter().all(|v| v.is_finite()) {
        Ok(affine)
    } else {
        Err(MALFORMED)
    }
}

impl From<SvgPathError> for SvgGlyphRefusal {
    fn from(_: SvgPathError) -> Self {
        MALFORMED
    }
}

/// The path a basic shape draws, in its local space: `None` for one that
/// draws nothing.
fn build_path(node: Node<'_, '_>, viewport: f32) -> Converted<Option<SvgPath>> {
    let mut path = PathBuilder::default();
    let read = |name: &str| {
        node.attribute(name)
            .map_or(Ok(0.0), |v| user_length(v, viewport))
    };
    match node.tag_name().name() {
        "path" => {
            let Some(data) = node.attribute("d") else {
                return Ok(None);
            };
            read_curves(data, |element| {
                if path.path.verbs.len() >= MAX_SVG_GLYPH_SEGMENTS {
                    return Err(TOO_COMPLEX);
                }
                match element {
                    PathEl::MoveTo(p) => path.move_to(p.x, p.y),
                    PathEl::LineTo(p) => path.line_to(p.x, p.y),
                    PathEl::QuadTo(c, p) => path.quad_to(c.x, c.y, p.x, p.y),
                    PathEl::CurveTo(c1, c2, p) => path.curve_to([c1.x, c1.y, c2.x, c2.y, p.x, p.y]),
                    PathEl::ClosePath => {
                        path.close();
                        Ok(())
                    }
                }
            })?;
        }
        "rect" => {
            let (width, height) = (read("width")?, read("height")?);
            if width <= 0.0 || height <= 0.0 {
                return Ok(None);
            }
            let rx = node
                .attribute("rx")
                .map(|value| user_length(value, viewport))
                .transpose()?;
            let ry = node
                .attribute("ry")
                .map(|value| user_length(value, viewport))
                .transpose()?;
            // One radius given stands for both.
            let (rx, ry) = match (rx, ry) {
                (None, None) => (0.0, 0.0),
                (Some(radius), None) | (None, Some(radius)) => (radius, radius),
                (Some(rx), Some(ry)) => (rx, ry),
            };
            let rx = rx.clamp(0.0, width / 2.0);
            let ry = ry.clamp(0.0, height / 2.0);
            path.rounded_rect([read("x")?, read("y")?, width, height], rx, ry)?;
        }
        "circle" => {
            let r = read("r")?;
            if r <= 0.0 {
                return Ok(None);
            }
            path.ellipse(read("cx")?, read("cy")?, r, r)?;
        }
        "ellipse" => {
            let (rx, ry) = (read("rx")?, read("ry")?);
            if rx <= 0.0 || ry <= 0.0 {
                return Ok(None);
            }
            path.ellipse(read("cx")?, read("cy")?, rx, ry)?;
        }
        "line" => {
            path.move_to(f64::from(read("x1")?), f64::from(read("y1")?))?;
            path.line_to(f64::from(read("x2")?), f64::from(read("y2")?))?;
        }
        name @ ("polyline" | "polygon") => {
            let points = node.attribute("points").unwrap_or_default();
            for (index, (x, y)) in svgtypes::PointsParser::from(points).enumerate() {
                if index == 0 {
                    path.move_to(x, y)?;
                } else {
                    path.line_to(x, y)?;
                }
            }
            if name == "polygon" {
                path.close();
            }
        }
        _ => return Err(unsupported(SvgFeature::Element)),
    }
    Ok((!path.path.verbs.is_empty()).then_some(path.path))
}

/// Builds an [`SvgPath`], refusing a coordinate that is not finite or lies
/// past [`MAX_SVG_COORD`].
#[derive(Default)]
struct PathBuilder {
    path: SvgPath,
}

impl PathBuilder {
    fn point(x: f64, y: f64) -> Converted<Point> {
        let (x, y) = (narrow(x)?, narrow(y)?);
        if x.abs() > MAX_SVG_COORD || y.abs() > MAX_SVG_COORD {
            return Err(MALFORMED);
        }
        Ok(Point::new(x, y))
    }

    fn move_to(&mut self, x: f64, y: f64) -> Converted<()> {
        self.path.points.push(Self::point(x, y)?);
        self.path.verbs.push(Verb::MoveTo);
        Ok(())
    }

    fn line_to(&mut self, x: f64, y: f64) -> Converted<()> {
        self.path.points.push(Self::point(x, y)?);
        self.path.verbs.push(Verb::LineTo);
        Ok(())
    }

    fn quad_to(&mut self, x1: f64, y1: f64, x: f64, y: f64) -> Converted<()> {
        self.path.points.push(Self::point(x1, y1)?);
        self.path.points.push(Self::point(x, y)?);
        self.path.verbs.push(Verb::QuadTo);
        Ok(())
    }

    fn curve_to(&mut self, [x1, y1, x2, y2, x, y]: [f64; 6]) -> Converted<()> {
        self.path.points.push(Self::point(x1, y1)?);
        self.path.points.push(Self::point(x2, y2)?);
        self.path.points.push(Self::point(x, y)?);
        self.path.verbs.push(Verb::CurveTo);
        Ok(())
    }

    fn close(&mut self) {
        if self
            .path
            .verbs
            .last()
            .is_some_and(|verb| *verb != Verb::Close)
        {
            self.path.verbs.push(Verb::Close);
        }
    }

    /// A rectangle whose corners are quarter ellipses of radii `rx`, `ry`.
    /// `[x, y, width, height]` with corners of radii `rx`, `ry`.
    fn rounded_rect(&mut self, rect: [f32; 4], rx: f32, ry: f32) -> Converted<()> {
        let [x, y, width, height] = rect.map(f64::from);
        let (rx, ry) = (f64::from(rx), f64::from(ry));
        let (kx, ky) = (rx * f64::from(KAPPA), ry * f64::from(KAPPA));
        let (right, bottom) = (x + width, y + height);
        self.move_to(x + rx, y)?;
        self.line_to(right - rx, y)?;
        if rx > 0.0 && ry > 0.0 {
            self.curve_to([right - rx + kx, y, right, y + ry - ky, right, y + ry])?;
        }
        self.line_to(right, bottom - ry)?;
        if rx > 0.0 && ry > 0.0 {
            self.curve_to([
                right,
                bottom - ry + ky,
                right - rx + kx,
                bottom,
                right - rx,
                bottom,
            ])?;
        }
        self.line_to(x + rx, bottom)?;
        if rx > 0.0 && ry > 0.0 {
            self.curve_to([x + rx - kx, bottom, x, bottom - ry + ky, x, bottom - ry])?;
        }
        self.line_to(x, y + ry)?;
        if rx > 0.0 && ry > 0.0 {
            self.curve_to([x, y + ry - ky, x + rx - kx, y, x + rx, y])?;
        }
        self.close();
        Ok(())
    }

    /// An ellipse about `(cx, cy)` of radii `rx`, `ry`, as four cubics.
    fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) -> Converted<()> {
        let (cx, cy, rx, ry) = (f64::from(cx), f64::from(cy), f64::from(rx), f64::from(ry));
        let (kx, ky) = (rx * f64::from(KAPPA), ry * f64::from(KAPPA));
        self.move_to(cx + rx, cy)?;
        self.curve_to([cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry])?;
        self.curve_to([cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy])?;
        self.curve_to([cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry])?;
        self.curve_to([cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy])?;
        self.close();
        Ok(())
    }
}

/// The tight box of `path`'s curves, which `objectBoundingBox` units read:
/// a curve's control points can lie outside it.
fn tight_bounds(path: &SvgPath) -> Option<GlyphRect> {
    use kurbo::Shape as _;
    let to_kurbo = |p: Point| kurbo::Point::new(f64::from(p.x), f64::from(p.y));
    let mut bounds: Option<kurbo::Rect> = None;
    let mut include = |rect: kurbo::Rect| {
        bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
    };
    let mut points = path.points.iter().copied();
    let mut current = kurbo::Point::ZERO;
    for verb in &path.verbs {
        match verb {
            Verb::MoveTo => {
                current = to_kurbo(points.next()?);
                include(kurbo::Rect::from_points(current, current));
            }
            Verb::LineTo => {
                let end = to_kurbo(points.next()?);
                include(kurbo::Line::new(current, end).bounding_box());
                current = end;
            }
            Verb::QuadTo => {
                let (c, end) = (to_kurbo(points.next()?), to_kurbo(points.next()?));
                include(kurbo::QuadBez::new(current, c, end).bounding_box());
                current = end;
            }
            Verb::CurveTo => {
                let (c1, c2, end) = (
                    to_kurbo(points.next()?),
                    to_kurbo(points.next()?),
                    to_kurbo(points.next()?),
                );
                include(kurbo::CubicBez::new(current, c1, c2, end).bounding_box());
                current = end;
            }
            Verb::Close => {}
        }
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the box of f32 points narrows back to f32"
    )]
    bounds.map(|b| GlyphRect {
        min_x: b.x0 as f32,
        min_y: b.y0 as f32,
        max_x: b.x1 as f32,
        max_y: b.y1 as f32,
    })
}

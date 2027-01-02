//! A display list's fingerprint: a hash of what its commands draw, read from
//! their values, never from a text form of them.
//!
//! Inspection asks it to tell two pictures of one length and bounds apart, so
//! it covers every value a command draws with: its transform, its op's fields,
//! the payload the op names (by content, not by position), and the paint,
//! path, image and paragraph behind them. A paragraph's font is read by its
//! face key, as the glyph caches read it, not by its bytes. Equal within one
//! build of the program, not across builds.
//!
//! The same walk feeds [`DisplayList::draws_as`], which compares two lists
//! value by value instead of hashing them: under [`Sink::COMPARES`] an image is
//! read by the allocation of its pixels, a 3D mesh by the allocations of its
//! geometry, and a path still in its constructed shape by that shape and its
//! offset, so the comparison never hashes pixels or builds curves.

use std::hash::{Hash, Hasher};
use std::mem;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Radius, Rect, Size};
use rustc_hash::FxHasher;

use super::border_band::BorderBand;
use super::box_shadow::{BoxShadowSide, EdgePlacement};
use super::command::{DrawCommand, DrawOp};
use super::line_mesh::{DrawnLines, LineMark, LineMesh, LineStroke, LineWidth};
use super::payload::{ImageRegionPlacement, NestedRRects, StoredPayload};
use super::{DisplayList, GlyphFill, ShapedParagraph};
use crate::paint::ColorFilter;
use crate::paint::{DashPattern, Image, ImageContent, ImageRange, ImageShader, Paint, Shader};
use crate::styling::{Color, ColorRamp, MeshHandles, MeshPoint};

impl DisplayList {
    /// A hash of what the list's commands draw, so two lists of one length
    /// and bounds that draw differently read apart in inspection.
    ///
    /// Equal for lists whose commands hold the same values bit for bit (so
    /// `0.0` and `-0.0` read apart), wherever each list
    /// keeps its payloads; equal within one build of the program, not across
    /// builds. A path that has not built its curves builds them here.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut fp = Fingerprint(FxHasher::default());
        for command in self {
            fp.command(command);
        }
        fp.0.finish()
    }

    /// Whether replaying the list draws what replaying `other` draws: the
    /// same commands in the same order, each under the same transform, with
    /// the same values bit for bit (so `0.0` and `-0.0` read apart, and a
    /// value that is not a number equals itself), wherever each list keeps
    /// its payloads.
    ///
    /// It compares what [`Self::fingerprint`] hashes, value by value, so it
    /// answers for certain where a hash answers almost surely. An image and a
    /// 3D mesh are compared by the allocations that hold their pixels or
    /// geometry, which never change once built: two decodings of one file, or
    /// two meshes built from the same vertices, read apart. A shaped paragraph that both lists
    /// draw from one allocation is its own equal, and none of its glyphs are read; one shaped
    /// twice is compared by its values.
    /// A path that is still the shape it was constructed as (a rectangle, an
    /// oval, a rounded rectangle) is compared by that shape and the offset it
    /// was moved by, and builds no curves. A shape moved after it was
    /// constructed may read apart from the same shape constructed at its new
    /// place, which costs a recording. It reads apart from the same curves
    /// drawn element by element. It costs the values of the commands up to the
    /// first that differs, and allocates only when one command's values
    /// outgrow `values`.
    #[must_use]
    pub fn draws_as(&self, other: &Self, values: &mut CommandValues) -> bool {
        if self.commands.len() != other.commands.len() {
            return false;
        }
        // Room for most commands at once, so the first comparison does not
        // grow it step by step.
        if values.0.capacity() == 0 {
            values.0.reserve(FIRST_VALUE_BYTES);
        }
        self.iter().zip(other).all(|(command, theirs)| {
            // Where a command stands and what kind it is tell most changed ones apart, before
            // any value it holds is read.
            if !same_bits(command.transform, theirs.transform)
                || mem::discriminant(command.op) != mem::discriminant(theirs.op)
            {
                return false;
            }
            let shared = shared_paragraph(command.op, theirs.op);
            let shared_program = shared_fragment_program(command.op, theirs.op);
            values.0.clear();
            Fingerprint(Values {
                written: &mut values.0,
                shared,
                shared_program,
            })
            .drawn(command);
            let mut against = Fingerprint(Against {
                expected: &values.0,
                same: true,
                shared,
                shared_program,
            });
            against.drawn(theirs);
            against.0.same && against.0.expected.is_empty()
        })
    }
}

/// Whether two transforms hold the same values bit for bit.
fn same_bits(a: &Matrix4, b: &Matrix4) -> bool {
    std::iter::zip(&a.m, &b.m).all(|(a, b)| a.to_bits() == b.to_bits())
}

/// The paragraph both ops draw, where they hold one allocation of it: a paragraph never changes
/// once shaped, so it is its own equal, whatever it holds.
fn shared_paragraph<'a>(a: &'a DrawOp, b: &'a DrawOp) -> Option<&'a ShapedParagraph> {
    fn drawn(op: &DrawOp) -> Option<&Arc<ShapedParagraph>> {
        match op {
            DrawOp::Paragraph { paragraph, .. } | DrawOp::ParagraphShadow { paragraph, .. } => {
                Some(paragraph)
            }
            _ => None,
        }
    }
    let (ours, theirs) = drawn(a).zip(drawn(b))?;
    Arc::ptr_eq(ours, theirs).then_some(&**ours)
}

/// The fragment program both ops draw when both reference the exact same
/// [`FragmentProgram`](crate::paint::FragmentProgram) registration, so
/// [`DisplayList::draws_as`] compares only uniforms and image slots without
/// copying multi-kilobyte WGSL source text into [`CommandValues`].
fn shared_fragment_program(a: &DrawOp, b: &DrawOp) -> Option<std::num::NonZeroU64> {
    fn drawn(op: &DrawOp) -> Option<&crate::paint::FragmentProgram> {
        let paint: &Paint = match op {
            DrawOp::Line { paint, .. }
            | DrawOp::Rect { paint, .. }
            | DrawOp::Oval { paint, .. }
            | DrawOp::RRect { paint, .. }
            | DrawOp::RSuperellipse { paint, .. }
            | DrawOp::Circle { paint, .. }
            | DrawOp::Path { paint, .. }
            | DrawOp::DRRect { paint, .. }
            | DrawOp::Arc { paint, .. }
            | DrawOp::Points { paint, .. }
            | DrawOp::Vertices { paint, .. }
            | DrawOp::MeshGradient { paint, .. }
            | DrawOp::Paint { paint }
            | DrawOp::SaveLayer { paint, .. } => paint,
            DrawOp::Image { paint, .. }
            | DrawOp::ImageRegion { paint, .. }
            | DrawOp::ImageRepeat { paint, .. }
            | DrawOp::ImageNineSlice { paint, .. }
            | DrawOp::ImageFiltered { paint, .. }
            | DrawOp::Atlas { paint, .. } => paint.as_deref()?,
            _ => return None,
        };
        match paint.shader.as_ref()? {
            Shader::Fragment(fragment) => Some(fragment.program()),
            _ => None,
        }
    }
    let (ours, theirs) = drawn(a).zip(drawn(b))?;
    (ours.id() == theirs.id()).then_some(ours.id())
}

/// The room [`CommandValues`] starts with: the values of a command that holds
/// no paragraph.
const FIRST_VALUE_BYTES: usize = 512;

/// Room for the values of one command, which [`DisplayList::draws_as`] reads
/// one list's command into to compare the other's with. A caller that
/// compares many lists keeps one, so a comparison allocates only when a
/// command outgrows the room the last ones left.
#[derive(Debug, Default)]
pub struct CommandValues(Vec<u8>);

impl CommandValues {
    /// Keeps room for `bytes` of values at most: a caller that holds the
    /// room between frames bounds what one long paragraph leaves behind.
    pub fn shrink_to(&mut self, bytes: usize) {
        self.0.clear();
        self.0.shrink_to(bytes);
    }
}

/// Where a fingerprint's values go: a hasher, or one of the two sinks that
/// compare one list's values with another's.
pub(crate) trait Sink: Hasher {
    /// Whether the values feed a comparison inside one frame, which must not
    /// cost an image's size or build a path's curves: an image is then fed as
    /// the allocation that holds its pixels, a 3D mesh as the allocations
    /// that hold its geometry, and a path still in its constructed shape as
    /// that shape. A hash feeds the pixels, the mesh's content hash and the
    /// curves, so it reads the same in the next run of the program.
    const COMPARES: bool;

    /// Whether a paragraph is one allocation that both commands of a comparison draw, which
    /// then says nothing of how they differ and is not fed. A hash reads every paragraph.
    fn shares(&self, _paragraph: &ShapedParagraph) -> bool {
        false
    }

    /// Whether `program` is the exact registration both commands of a comparison draw.
    fn shares_program(&self, _program: &crate::paint::FragmentProgram) -> bool {
        false
    }
}

impl Sink for FxHasher {
    const COMPARES: bool = false;
}

/// The values of one command, written into the room a comparison was lent.
struct Values<'a> {
    written: &'a mut Vec<u8>,
    /// The paragraph the other command draws too.
    shared: Option<&'a ShapedParagraph>,
    /// The fragment program registration the other command draws too.
    shared_program: Option<std::num::NonZeroU64>,
}

impl Hasher for Values<'_> {
    fn write(&mut self, bytes: &[u8]) {
        self.written.extend_from_slice(bytes);
    }

    /// Nothing reads a hash of the kept values.
    fn finish(&self) -> u64 {
        0
    }
}

impl Sink for Values<'_> {
    const COMPARES: bool = true;

    fn shares(&self, paragraph: &ShapedParagraph) -> bool {
        self.shared
            .is_some_and(|shared| std::ptr::eq(shared, paragraph))
    }

    fn shares_program(&self, program: &crate::paint::FragmentProgram) -> bool {
        self.shared_program == Some(program.id())
    }
}

/// The values of one command read against the kept values of another:
/// `same` while every value fed so far was the next of `expected`.
struct Against<'a> {
    expected: &'a [u8],
    same: bool,
    /// The paragraph the other command draws too.
    shared: Option<&'a ShapedParagraph>,
    /// The fragment program registration the other command draws too.
    shared_program: Option<std::num::NonZeroU64>,
}

impl Hasher for Against<'_> {
    fn write(&mut self, bytes: &[u8]) {
        match self.expected.split_at_checked(bytes.len()) {
            Some((next, rest)) if self.same && next == bytes => self.expected = rest,
            _ => self.same = false,
        }
    }

    /// Nothing reads a hash of the compared values.
    fn finish(&self) -> u64 {
        0
    }
}

impl Sink for Against<'_> {
    const COMPARES: bool = true;

    fn shares(&self, paragraph: &ShapedParagraph) -> bool {
        self.shared
            .is_some_and(|shared| std::ptr::eq(shared, paragraph))
    }

    fn shares_program(&self, program: &crate::paint::FragmentProgram) -> bool {
        self.shared_program == Some(program.id())
    }
}

/// The sink a fingerprint is taken with, and how each value feeds it.
pub(crate) struct Fingerprint<S = FxHasher>(S);

impl<S: Sink> Fingerprint<S> {
    /// One command: its transform, its op and the payload the op names.
    fn command(&mut self, command: DrawCommand<'_>) {
        self.matrix(command.transform);
        self.drawn(command);
    }

    /// What a command draws, wherever it stands: its op and the payload the op names.
    fn drawn(&mut self, command: DrawCommand<'_>) {
        self.op(command.op);
        match command.op.payload_index() {
            Some(index) => {
                self.tag(&Some(()));
                self.stored(command.payloads.get(index));
            }
            None => self.tag(&None::<()>),
        }
    }

    pub(crate) fn f64(&mut self, value: f64) {
        self.0.write_u64(value.to_bits());
    }

    pub(crate) fn f32(&mut self, value: f32) {
        self.0.write_u32(value.to_bits());
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.0.write_u64(value);
    }

    pub(crate) fn bool(&mut self, value: bool) {
        self.0.write_u8(u8::from(value));
    }

    /// Which variant `value` is: all an enum without fields holds, and the
    /// first word of one with fields, whose fields the caller feeds apart:
    /// an enum fed by its tag alone is one without fields.
    pub(crate) fn tag<T>(&mut self, value: &T) {
        mem::discriminant(value).hash(&mut self.0);
    }

    pub(crate) fn len(&mut self, len: usize) {
        self.0.write_usize(len);
    }

    /// The points of `mesh`, and the triangles where it has some.
    fn line_mesh(&mut self, mesh: &LineMesh) {
        if S::COMPARES {
            // The allocation holds them, and none changes once it is made.
            self.0.write_usize(mesh.address());
            return;
        }
        self.len(mesh.points().len());
        for &[x, y] in mesh.points() {
            self.f32(x);
            self.f32(y);
        }
        self.len(mesh.triangles().len());
        for &corner in mesh.triangles() {
            self.0.write_u32(corner);
        }
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.len(bytes.len());
        self.0.write(bytes);
    }

    pub(crate) fn point(&mut self, point: Point<f64>) {
        self.f64(point.x);
        self.f64(point.y);
    }

    fn points(&mut self, points: &[Point<f64>]) {
        self.len(points.len());
        for &point in points {
            self.point(point);
        }
    }

    pub(crate) fn offset(&mut self, offset: Offset<f64>) {
        self.f64(offset.dx);
        self.f64(offset.dy);
    }

    fn size(&mut self, size: Size<f64>) {
        self.f64(size.width);
        self.f64(size.height);
    }

    pub(crate) fn rect(&mut self, rect: &Rect<f64>) {
        self.point(rect.min);
        self.point(rect.max);
    }

    fn option_rect(&mut self, rect: Option<&Rect<f64>>) {
        self.tag(&rect);
        if let Some(rect) = rect {
            self.rect(rect);
        }
    }

    fn radius(&mut self, radius: Radius<f64>) {
        self.f64(radius.x);
        self.f64(radius.y);
    }

    pub(crate) fn rrect(&mut self, rrect: &RRect) {
        self.rect(&rrect.rect);
        self.radius(rrect.top_left);
        self.radius(rrect.top_right);
        self.radius(rrect.bottom_right);
        self.radius(rrect.bottom_left);
    }

    pub(crate) fn rsuperellipse(&mut self, rsuperellipse: &RSuperellipse) {
        self.rect(&rsuperellipse.outer_rect());
        self.radius(rsuperellipse.tl_radius());
        self.radius(rsuperellipse.tr_radius());
        self.radius(rsuperellipse.br_radius());
        self.radius(rsuperellipse.bl_radius());
    }

    fn matrix(&mut self, matrix: &Matrix4) {
        for &value in &matrix.m {
            self.f64(value);
        }
    }

    fn color(&mut self, color: Color) {
        for value in color.to_rgba_f32_array() {
            self.f32(value);
        }
    }

    fn colors(&mut self, colors: Option<&[Color]>) {
        self.tag(&colors);
        if let Some(colors) = colors {
            self.len(colors.len());
            for &color in colors {
                self.color(color);
            }
        }
    }

    fn f64s(&mut self, values: &[f64]) {
        self.len(values.len());
        for &value in values {
            self.f64(value);
        }
    }

    fn paint(&mut self, paint: &Paint) {
        let Paint {
            style,
            color,
            stroke_width,
            stroke_cap,
            stroke_join,
            stroke_miter_limit,
            blend_mode,
            anti_alias,
            shares_edges,
            filter_quality,
            shader,
            mask_filter,
            dash_pattern,
        } = paint;
        self.tag(style);
        self.color(*color);
        self.f64(*stroke_width);
        self.tag(stroke_cap);
        self.tag(stroke_join);
        self.f64(*stroke_miter_limit);
        self.tag(blend_mode);
        self.bool(*anti_alias);
        self.bool(*shares_edges);
        self.tag(filter_quality);
        self.tag(shader);
        if let Some(shader) = shader {
            self.shader(shader);
        }
        self.tag(mask_filter);
        if let Some(mask_filter) = mask_filter {
            self.tag(&mask_filter.style());
            self.f64(mask_filter.sigma());
        }
        self.tag(dash_pattern);
        if let Some(DashPattern { intervals, phase }) = dash_pattern {
            self.f64s(intervals);
            self.f64(*phase);
        }
    }

    fn option_paint(&mut self, paint: Option<&Paint>) {
        self.tag(&paint);
        if let Some(paint) = paint {
            self.paint(paint);
        }
    }

    fn ramp(&mut self, ramp: &ColorRamp) {
        self.len(ramp.stops().len());
        for stop in ramp.stops() {
            self.f64(stop.at);
            self.color(stop.color);
        }
        self.tag(&ramp.color_space());
        self.tag(&ramp.alpha());
    }

    fn shader(&mut self, shader: &Shader) {
        self.tag(shader);
        match shader {
            Shader::LinearGradient {
                from,
                to,
                ramp,
                tile_mode,
            } => {
                self.offset(*from);
                self.offset(*to);
                self.ramp(ramp);
                self.tag(tile_mode);
            }
            Shader::RadialGradient {
                center,
                radius,
                ramp,
                tile_mode,
                focal,
                focal_radius,
            } => {
                self.offset(*center);
                self.f64(*radius);
                self.ramp(ramp);
                self.tag(tile_mode);
                self.tag(focal);
                if let Some(focal) = focal {
                    self.offset(*focal);
                }
                self.tag(focal_radius);
                if let Some(focal_radius) = focal_radius {
                    self.f64(*focal_radius);
                }
            }
            Shader::SweepGradient {
                center,
                ramp,
                tile_mode,
                start_angle,
                end_angle,
            } => {
                self.offset(*center);
                self.ramp(ramp);
                self.tag(tile_mode);
                self.f64(*start_angle);
                self.f64(*end_angle);
            }
            Shader::Solid { color } => self.color(*color),
            Shader::Image(img) => {
                self.image_shader(img);
            }
            Shader::Fragment(fragment) => {
                if !self.0.shares_program(fragment.program()) {
                    self.bytes(fragment.program().wgsl_source().as_bytes());
                }
                self.len(fragment.program().uniform_bytes());
                self.bytes(fragment.uniform_bytes());
                for slot in fragment.images() {
                    self.tag(slot);
                    if let Some(img) = slot {
                        self.image_shader(img);
                    }
                }
            }
        }
    }

    fn image_shader(&mut self, img: &ImageShader) {
        let ImageShader {
            image,
            tile_mode_x,
            tile_mode_y,
            transform,
            filter_quality,
        } = img;
        self.tag(image);
        if let Some(image) = image {
            self.image(image);
        }
        self.tag(tile_mode_x);
        self.tag(tile_mode_y);
        self.tag(transform);
        if let Some(transform) = transform {
            for value in transform.iter().flatten() {
                self.f64(*value);
            }
        }
        self.tag(filter_quality);
        if let Some(filter_quality) = filter_quality {
            self.tag(filter_quality);
        }
    }

    fn image(&mut self, image: &Image) {
        self.0.write_u32(image.width());
        self.0.write_u32(image.height());
        if S::COMPARES {
            // The allocation holds the pixels and their range, or the KTX2
            // blocks, none of which changes once the image is built.
            self.0.write_usize(image.data_ptr());
            return;
        }
        let content = image.content();
        self.tag(&content);
        match content {
            // The size and the byte count `bytes` writes fix the depth: an
            // `Rgba16Float` image takes twice the bytes of an RGBA8 one of its size.
            ImageContent::Pixels { bytes, .. } => {
                self.bytes(bytes);
                self.image_range(image.range());
            }
            ImageContent::Ktx2(ktx2) => {
                ktx2.format().hash(&mut self.0);
                self.len(ktx2.levels().len());
                for level in ktx2.levels() {
                    self.0.write_u32(level.width());
                    self.0.write_u32(level.height());
                    self.bytes(level.bytes());
                }
            }
        }
    }

    /// What an image's pixels mean above SDR white: its range, and a gain map's
    /// samples and metadata.
    fn image_range(&mut self, range: &ImageRange) {
        self.tag(range);
        if let ImageRange::GainMapped(gain_map) = range {
            let pixels = gain_map.pixels();
            self.0.write_u32(pixels.width());
            self.0.write_u32(pixels.height());
            self.tag(&pixels.channels());
            self.bytes(pixels.data());
            let metadata = gain_map.metadata();
            for values in [
                metadata.gain_min,
                metadata.gain_max,
                metadata.gamma,
                metadata.offset_base,
                metadata.offset_alternate,
            ] {
                for value in values {
                    self.f32(value);
                }
            }
            self.f32(metadata.headroom_base);
            self.f32(metadata.headroom_alternate);
        }
    }

    fn color_filter(&mut self, filter: &ColorFilter) {
        self.tag(filter);
        match filter {
            ColorFilter::Mode { color, blend_mode } => {
                self.color(*color);
                self.tag(blend_mode);
            }
            ColorFilter::Matrix(matrix) => {
                for &value in matrix.values() {
                    self.f32(value);
                }
            }
            ColorFilter::ModeThenMatrix {
                color,
                blend_mode,
                matrix,
            } => {
                self.color(*color);
                self.tag(blend_mode);
                for &value in matrix.values() {
                    self.f32(value);
                }
            }
            ColorFilter::LinearToSrgbGamma | ColorFilter::SrgbToLinearGamma => {}
        }
    }

    fn glyph_fill(&mut self, fill: &GlyphFill) {
        self.tag(fill);
        match fill {
            GlyphFill::Color(color) => self.color(*color),
            GlyphFill::Gradient(placed) => {
                self.shader(placed.shader());
                self.rect(&placed.bounds());
            }
        }
    }

    fn paragraph(&mut self, paragraph: &ShapedParagraph) {
        if self.0.shares(paragraph) {
            return;
        }
        self.bytes(paragraph.text.as_bytes());
        self.size(paragraph.size);
        self.len(paragraph.lines);
        self.len(paragraph.faces.len());
        for face in &paragraph.faces {
            // By key, as the glyph caches read a face: hashing its bytes would
            // cost the font's size on every inspection.
            face.key().hash(&mut self.0);
        }
        self.len(paragraph.coords.len());
        for &coord in &paragraph.coords {
            self.0.write_i16(coord);
        }
        self.len(paragraph.runs.len());
        for run in &paragraph.runs {
            self.0.write_u32(run.face);
            self.f32(run.font_size);
            self.0.write_u32(run.coords.start);
            self.0.write_u32(run.coords.end);
            run.synthesis.hash(&mut self.0);
            let fill = run.fill.and_then(|own| paragraph.fills.get(own));
            self.tag(&fill);
            if let Some(fill) = fill {
                self.glyph_fill(fill);
            }
            self.f32(run.baseline);
            self.0.write_u32(run.glyphs.start);
            self.0.write_u32(run.glyphs.end);
        }
        self.len(paragraph.glyphs.len());
        for glyph in &paragraph.glyphs {
            self.0.write_u16(glyph.id);
            self.f32(glyph.x);
            self.f32(glyph.dy);
        }
        self.bool(paragraph.turns.is_some());
        if let Some(turns) = &paragraph.turns {
            for turn in &turns.0 {
                let (cos, sin) = turn.cos_sin();
                self.f32(cos);
                self.f32(sin);
            }
        }
    }

    fn stored(&mut self, payload: Option<&StoredPayload>) {
        self.tag(&payload);
        let Some(payload) = payload else { return };
        self.tag(payload);
        match payload {
            StoredPayload::Path(path) => path.read().fingerprint(self),
            StoredPayload::RRect(rrect) => self.rrect(rrect.read()),
            StoredPayload::RSuperellipse(rse) => self.rsuperellipse(rse.read()),
            StoredPayload::NestedRRects(rrects) => {
                let NestedRRects { outer, inner } = rrects.read();
                self.rrect(outer);
                self.rrect(inner);
            }
            StoredPayload::BorderBand(band) => {
                let BorderBand {
                    outer,
                    widths,
                    colors,
                    edges,
                } = band.read();
                self.rrect(outer);
                for width in [widths.left, widths.top, widths.right, widths.bottom] {
                    self.f64(width);
                }
                for color in colors {
                    self.color(*color);
                }
                self.bool(*edges == EdgePlacement::DeviceGrid);
            }
            StoredPayload::ImageRegion(region) => {
                let ImageRegionPlacement {
                    src,
                    dst,
                    tile,
                    repeat,
                    filter,
                } = region.read();
                self.rect(src);
                self.rect(dst);
                self.option_rect(tile.as_ref());
                self.tag(repeat);
                self.tag(filter);
                if let Some(filter) = filter {
                    self.color_filter(filter);
                }
            }
            StoredPayload::ImageNineSlice(slice) => {
                let slice = slice.read();
                self.rect(&slice.center_slice);
                self.rect(&slice.dst);
            }
            StoredPayload::Texture(placement) => {
                let placement = placement.read();
                self.rect(&placement.dst);
                self.option_rect(placement.src.as_ref());
                self.tag(&placement.filter_quality);
                self.f64(placement.opacity);
            }
            StoredPayload::Vertices(mesh) => {
                let mesh = mesh.read();
                self.tag(&mesh.mode);
                self.points(&mesh.vertices);
                self.colors(mesh.colors.as_deref());
                self.tag(&mesh.tex_coords);
                if let Some(tex_coords) = &mesh.tex_coords {
                    self.points(tex_coords);
                }
                self.len(mesh.indices.len());
                for &index in &mesh.indices {
                    self.0.write_u32(index);
                }
            }
            StoredPayload::MeshGradient(mesh) => {
                let mesh = mesh.read();
                self.len(mesh.columns());
                self.tag(&mesh.color_space());
                self.len(mesh.points().len());
                for MeshPoint { at, color, handles } in mesh.points() {
                    self.f64(at.x);
                    self.f64(at.y);
                    self.color(*color);
                    self.tag(handles);
                    if let Some(MeshHandles {
                        left,
                        top,
                        right,
                        bottom,
                    }) = handles
                    {
                        for handle in [left, top, right, bottom] {
                            self.f64(handle.dx);
                            self.f64(handle.dy);
                        }
                    }
                }
            }
            StoredPayload::Lines(lines) => {
                let DrawnLines { mesh, stroke } = lines.read();
                let LineStroke { width, pattern } = stroke;
                self.line_mesh(mesh);
                self.tag(width);
                match width {
                    LineWidth::Local(width) | LineWidth::Physical(width) => self.f64(*width),
                    LineWidth::PhysicalByScale(stops) => {
                        self.len(stops.stops().len());
                        for &(scale, width) in stops.stops() {
                            self.f64(scale);
                            self.f64(width);
                        }
                    }
                }
                self.0.write_u8(u8::from(pattern.is_some()));
                if let Some(pattern) = pattern {
                    self.f64(pattern.every());
                    self.tag(&pattern.mark());
                    if let LineMark::Dash(on) = pattern.mark() {
                        self.f64(on);
                    }
                }
            }
            StoredPayload::Areas(areas) => self.line_mesh(areas.read().outline()),
            StoredPayload::Atlas(atlas) => {
                let atlas = atlas.read();
                self.len(atlas.sprites.len());
                for sprite in &atlas.sprites {
                    self.rect(sprite);
                }
                self.len(atlas.transforms.len());
                for transform in &atlas.transforms {
                    self.matrix(transform);
                }
                self.colors(atlas.colors.as_deref());
                self.tag(&atlas.blend_mode);
            }
            StoredPayload::ColorFilter(filter) => self.color_filter(filter.read()),
            StoredPayload::Spatial(spatial) => {
                let spatial = spatial.read();
                self.tag(spatial);
                match spatial {
                    super::payload::SpatialPlacement::Scene3d(scene) => {
                        self.scene3d(scene);
                    }
                    super::payload::SpatialPlacement::CardScene3d(group) => {
                        self.card_scene3d(group);
                    }
                }
            }
        }
    }

    fn camera_3d(&mut self, cam: &crate::scene3d::Camera3d) {
        for v in cam.eye {
            self.f64(v);
        }
        for v in cam.target {
            self.f64(v);
        }
        for v in cam.up {
            self.f64(v);
        }
        self.tag(&cam.projection);
        match cam.projection {
            crate::scene3d::Projection3d::Perspective {
                fov_y_radians,
                z_near,
                z_far,
            } => {
                self.f64(fov_y_radians);
                self.f64(z_near);
                self.f64(z_far);
            }
            crate::scene3d::Projection3d::Orthographic {
                half_height,
                z_near,
                z_far,
            } => {
                self.f64(half_height);
                self.f64(z_near);
                self.f64(z_far);
            }
        }
    }

    fn scene3d(&mut self, scene: &crate::scene3d::Scene3d) {
        self.camera_3d(scene.camera());
        self.0.write_u32(scene.msaa_samples());
        self.color(scene.clear_color());
        let env = scene.environment();
        for v in env.radiance.coefficients().iter().flatten() {
            self.f32(*v);
        }
        self.tag(&env.reflection);
        if let Some(map) = &env.reflection {
            if S::COMPARES {
                self.0.write_usize(map.texels().as_ptr().addr());
            } else {
                self.0.write_u64(map.content_hash());
            }
        }
        self.f32(env.intensity);
        self.len(scene.punctual_lights().len());
        for light in scene.punctual_lights() {
            self.tag(light);
            match light {
                crate::scene3d::PunctualLight3d::Point(point) => {
                    for v in point.position.into_iter().chain(point.color) {
                        self.f32(v);
                    }
                    self.f32(point.intensity);
                    self.f32(point.range);
                    self.bool(point.casts_shadows);
                }
                crate::scene3d::PunctualLight3d::Spot(spot) => {
                    for v in spot
                        .position
                        .into_iter()
                        .chain(spot.direction)
                        .chain(spot.color)
                    {
                        self.f32(v);
                    }
                    self.f32(spot.intensity);
                    self.f32(spot.range);
                    self.f32(spot.inner_cone_angle);
                    self.f32(spot.outer_cone_angle);
                    self.bool(spot.casts_shadows);
                }
            }
        }
        self.len(scene.lights().len());
        for light in scene.lights() {
            for v in light.direction {
                self.f32(v);
            }
            for v in light.color {
                self.f32(v);
            }
            self.f32(light.intensity);
            self.bool(light.casts_shadows);
        }
        self.len(scene.instances().len());
        for inst in scene.instances() {
            // Every field by its name, so that a new one does not compile until it is written.
            let crate::scene3d::MeshInstance3d {
                mesh,
                material,
                transform,
                pose,
                weights,
            } = inst;
            // A mesh never changes once built: its id names it, its joints, its targets and its colours, as an image's
            // allocation names the image.
            self.0.write_u64(if S::COMPARES {
                mesh.id().get()
            } else {
                mesh.content_hash()
            });
            self.matrix(transform);
            self.tag(pose);
            if let Some(pose) = pose {
                self.len(pose.joint_count());
                for part in pose.parts() {
                    self.f32(part);
                }
            }
            self.tag(weights);
            if let Some(weights) = weights {
                self.len(weights.weights().len());
                for &weight in weights.weights() {
                    self.f32(weight);
                }
            }
            // Every field by its name, so that a new one does not compile until it is written.
            let crate::scene3d::PbrMaterial {
                base_color,
                metallic,
                roughness,
                emissive,
                base_color_texture,
                surface_size,
                metallic_roughness_texture,
                normal_texture,
                normal_scale,
                emissive_texture,
                occlusion_texture,
                occlusion_strength,
                alpha_mode,
                wrap,
                pixelated,
                second_maps,
                unlit,
                double_sided,
            } = material;
            for &v in base_color {
                self.f32(v);
            }
            self.f32(*metallic);
            self.f32(*roughness);
            for &v in emissive {
                self.f32(v);
            }
            self.tag(alpha_mode);
            if let crate::scene3d::AlphaMode::Cutout { cutoff } = alpha_mode {
                self.f32(*cutoff);
            }
            wrap.hash(&mut self.0);
            self.bool(*pixelated);
            second_maps.hash(&mut self.0);
            self.bool(*unlit);
            self.bool(*double_sided);
            self.0.write_u32(surface_size.0);
            self.0.write_u32(surface_size.1);
            self.tag(base_color_texture);
            match base_color_texture {
                Some(crate::scene3d::SurfaceContent::Image(img)) => self.image(img),
                Some(crate::scene3d::SurfaceContent::Picture { list, background }) => {
                    self.picture(list);
                    self.color(*background);
                }
                Some(crate::scene3d::SurfaceContent::Layer(surface)) => self.layer_surface(surface),
                None => {}
            }
            self.tag(metallic_roughness_texture);
            if let Some(img) = metallic_roughness_texture {
                self.image(img);
            }
            self.tag(normal_texture);
            if let Some(img) = normal_texture {
                self.image(img);
            }
            self.f32(*normal_scale);
            self.tag(emissive_texture);
            if let Some(img) = emissive_texture {
                self.image(img);
            }
            self.tag(occlusion_texture);
            if let Some(img) = occlusion_texture {
                self.image(img);
            }
            self.f32(*occlusion_strength);
        }
    }

    /// A 2D surface a 3D op samples: its commands through this sink, so a
    /// comparison reads their values as it reads the outer list's
    /// (`SurfacePicture` bounds the nesting at `MAX_SURFACE_DEPTH`).
    fn picture(&mut self, list: &DisplayList) {
        self.len(list.len());
        for command in list {
            self.command(command);
        }
    }

    /// A surface drawn from a layer subtree: the subtree is the scene's, so its identity and
    /// size are what the op itself carries.
    fn layer_surface(&mut self, surface: &crate::scene3d::LayerSurface) {
        self.u64(surface.id.get().get());
        self.f64(surface.size.width);
        self.f64(surface.size.height);
    }

    fn card_scene3d(&mut self, group: &crate::scene3d::CardScene3d) {
        self.tag(&group.explicit_camera());
        if let Some(cam) = group.explicit_camera() {
            self.camera_3d(cam);
        }
        self.f64(group.perspective_distance());
        self.bool(group.uses_wboit());
        self.len(group.cards().len());
        for card in group.cards() {
            self.f64(card.width);
            self.f64(card.height);
            self.matrix(&card.transform);
            self.f32(card.opacity);
            self.bool(card.double_sided);
            self.tag(&card.content);
            match &card.content {
                crate::scene3d::SurfaceContent::Picture { list, background } => {
                    self.picture(list);
                    self.color(*background);
                }
                crate::scene3d::SurfaceContent::Image(img) => self.image(img),
                crate::scene3d::SurfaceContent::Layer(surface) => self.layer_surface(surface),
            }
            self.tag(&card.custom_shader);
            if let Some(shader) = &card.custom_shader {
                self.bytes(shader.program().wgsl_source().as_bytes());
                self.len(shader.program().uniform_bytes());
                self.bytes(shader.uniform_bytes());
            }
        }
    }

    /// An op's own values; the payload it names is fed apart, by content.
    #[expect(
        clippy::match_same_arms,
        reason = "one arm per `DrawOp` variant family keeps the hashed fields of each op readable and in step with its definition"
    )]
    fn op(&mut self, op: &DrawOp) {
        self.tag(op);
        match op {
            DrawOp::ClipRect {
                rect,
                clip_op,
                clip_behavior,
            } => {
                self.rect(rect);
                self.tag(clip_op);
                self.tag(clip_behavior);
            }
            DrawOp::ClipRRect {
                rrect: _,
                clip_op,
                clip_behavior,
            }
            | DrawOp::ClipRSuperellipse {
                rsuperellipse: _,
                clip_op,
                clip_behavior,
            }
            | DrawOp::ClipPath {
                path: _,
                clip_op,
                clip_behavior,
            } => {
                self.tag(clip_op);
                self.tag(clip_behavior);
            }
            DrawOp::Line { p1, p2, paint } => {
                self.point(*p1);
                self.point(*p2);
                self.paint(paint);
            }
            DrawOp::Rect { rect, paint } | DrawOp::Oval { rect, paint } => {
                self.rect(rect);
                self.paint(paint);
            }
            DrawOp::RRect { rrect: _, paint }
            | DrawOp::RSuperellipse {
                rsuperellipse: _,
                paint,
            } => {
                self.paint(paint);
            }
            DrawOp::Circle {
                center,
                radius,
                paint,
            } => {
                self.point(*center);
                self.f64(*radius);
                self.paint(paint);
            }
            DrawOp::Path { path: _, paint } | DrawOp::DRRect { rrects: _, paint } => {
                self.paint(paint);
            }
            // The payload holds all of it.
            DrawOp::Border { band: _ } => {}
            DrawOp::Paragraph {
                paragraph,
                offset,
                fill,
            } => {
                self.paragraph(paragraph);
                self.offset(*offset);
                self.glyph_fill(fill);
            }
            DrawOp::ParagraphShadow {
                paragraph,
                offset,
                color,
                sigma,
            } => {
                self.paragraph(paragraph);
                self.offset(*offset);
                self.color(*color);
                self.f32(sigma.get());
            }
            DrawOp::Image { image, dst, paint } => {
                self.image(image);
                self.rect(dst);
                self.option_paint(paint.as_deref());
            }
            DrawOp::ImageRegion {
                image,
                region: _,
                paint,
            } => {
                self.image(image);
                self.option_paint(paint.as_deref());
            }
            DrawOp::ImageRepeat {
                image,
                dst,
                repeat,
                paint,
            } => {
                self.image(image);
                self.rect(dst);
                self.tag(repeat);
                self.option_paint(paint.as_deref());
            }
            DrawOp::ImageNineSlice {
                image,
                placement: _,
                paint,
            } => {
                self.image(image);
                self.option_paint(paint.as_deref());
            }
            DrawOp::ImageFiltered {
                image,
                dst,
                filter: _,
                paint,
            } => {
                self.image(image);
                self.rect(dst);
                self.option_paint(paint.as_deref());
            }
            DrawOp::Texture {
                texture_id,
                placement: _,
            } => {
                self.u64(texture_id.get());
            }
            DrawOp::NativeView { view, dst } => {
                self.u64(view.get());
                self.rect(dst);
            }
            DrawOp::Shadow {
                path: _,
                color,
                elevation,
            } => {
                self.color(*color);
                self.f64(*elevation);
            }
            DrawOp::BoxShadow {
                silhouette: _,
                side,
                offset,
                sigma,
                color,
            } => {
                match side {
                    BoxShadowSide::Outer => self.bool(false),
                    BoxShadowSide::Inset { spread, cut } => {
                        self.bool(true);
                        self.f64(*spread);
                        self.bool(*cut == EdgePlacement::DeviceGrid);
                    }
                }
                self.offset(*offset);
                self.f32(sigma.get());
                self.color(*color);
            }
            DrawOp::Arc {
                rect,
                start_angle,
                sweep_angle,
                use_center,
                paint,
            } => {
                self.rect(rect);
                self.f64(*start_angle);
                self.f64(*sweep_angle);
                self.bool(*use_center);
                self.paint(paint);
            }
            DrawOp::Points {
                mode,
                points,
                paint,
            } => {
                self.tag(mode);
                self.points(points);
                self.paint(paint);
            }
            DrawOp::Vertices {
                mesh: _,
                blend_mode,
                paint,
            } => {
                self.tag(blend_mode);
                self.paint(paint);
            }
            DrawOp::MeshGradient {
                rect,
                mesh: _,
                paint,
            } => {
                self.rect(rect);
                self.paint(paint);
            }
            DrawOp::LineMesh { lines: _, color } | DrawOp::AreaMesh { areas: _, color } => {
                self.color(*color);
            }
            DrawOp::Color { color, blend_mode } => {
                self.color(*color);
                self.tag(blend_mode);
            }
            DrawOp::Paint { paint } => self.paint(paint),
            DrawOp::Atlas {
                image,
                atlas: _,
                paint,
            } => {
                self.image(image);
                self.option_paint(paint.as_deref());
            }
            DrawOp::Spatial { dst, spatial: _ } => {
                self.rect(dst);
            }
            DrawOp::SaveLayer { bounds, paint } => {
                self.option_rect(bounds.as_ref());
                self.paint(paint);
            }
            DrawOp::RestoreLayer | DrawOp::Save | DrawOp::Restore => {}
        }
    }
}

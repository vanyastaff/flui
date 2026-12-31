//! The draws of image shaders and of fragment programs, and those of the lines and areas of a mesh.

use std::ops::Range;

use flui_painting::{
    LineMark, LinePattern,
    paint::{BlendMode, CoverageClass, FragmentShader, ImageShader, VertexBlendMode},
};

use super::{DrawRun, DrawSegment, RecordError, ScissorRect};
use crate::{
    device::samples::SingleCoverage,
    pixel_space::RootRect,
    record::{
        budget::{BudgetVec, RecordingBudget},
        clip_chain::{ClipChain, ClipForm},
        clip_slot::ClipSlot,
        ink::{PixelBox, sdf_box_bounds},
        line_cache::LinePlace,
        path_tiles::DrawnLean,
    },
    resources::{generation::Generation, recency::EntryId},
    shaders::keys::ShaderGeometryKind,
};

/// What a [`ShaderFill`] is filled with.
#[derive(Clone, Debug)]
pub(crate) enum ShaderFillPaint {
    Image(ImageShader),
    Program {
        shader: FragmentShader,
        /// The box `uv` spans, `[x, y, width, height]` from the origin of the fill's bounds:
        /// a box is drawn at the edges the device grid gives it, and its program reads where it
        /// was recorded. The vertices of a mesh hold their `uv`.
        uv_box: [f32; 4],
    },
    /// A gradient, which fills a [`ShaderFillGeometry::TexturedMesh`] alone: over any other
    /// shape it is an instance of a gradient's own arena.
    Gradient(MeshGradient),
    /// A gradient over a grid of points, which fills a [`ShaderFillGeometry::Patches`] alone.
    Patches(GradientPatches),
    /// The pen of a line mesh, which fills a [`ShaderFillGeometry::Lines`] or a
    /// [`ShaderFillGeometry::Area`] alone.
    Pen(LinePen),
    /// A program that masks what its target holds (`ProgramUse::Mask`,
    /// ADR-0467 §2).
    Mask {
        shader: FragmentShader,
        hides: Hides,
    },
}

/// Whose pixels under a mask are not shown where the device refuses its program: they must not be shown
/// unmasked (ADR-0467 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hides {
    /// Those of the layer it is drawn in.
    ItsLayer,
    /// Those of the layer around that one as well: the mask is mixed with it by a mode that reads what is
    /// there, and is drawn in a layer of its own for that.
    TheLayerAroundToo,
}

/// A gradient read at the points a mesh names, as `mesh_gradient.wgsl` takes it. A colour is one
/// too, the same at every point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshGradient {
    /// Where the first of its stops stands among those of the segment.
    pub(crate) first_stop: u32,
    pub(crate) stop_count: u32,
    /// `tile_mode | (encoding << 2) | (kind << GRADIENT_KIND_SHIFT)`.
    pub(crate) flags: u32,
    /// The size of the box its places are measured in, which holds every point of the mesh.
    pub(crate) box_size: [f32; 2],
    /// The geometry of its kind, as [`GradientHeader`](crate::record::effects::gradient_header::GradientHeader)
    /// holds it.
    pub(crate) geometry: [f32; 4],
    pub(crate) focal: [f32; 4],
}

/// The colour and the width of the lines of a mesh, as `include/mesh_pen.wgsl` has them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LinePen {
    /// Straight, without its alpha, which is the opacity of the fill.
    color: [f32; 3],
    /// In device pixels.
    half_width: f32,
    /// What the lines have of the colour.
    share: f32,
    pattern: PenPattern,
}

/// What a pen repeats along its lines; all zeros where it draws them whole.
#[derive(Clone, Copy, Debug)]
struct PenPattern {
    /// How long one is in units of the mesh, below zero where it goes against the line.
    every: f32,
    /// What part of it is a dash; none where it is an arrow.
    dash: f32,
    /// Device pixels in a unit of the mesh.
    scale: f32,
}

impl LinePen {
    /// The one of lines `width` device pixels wide. A line narrower than a pixel would miss the
    /// centres of the pixels it crosses: it is drawn a pixel wide in a share of its colour.
    pub(crate) const fn of_width(color: [f32; 3], width: f32) -> Self {
        Self {
            color,
            half_width: (width * 0.5).max(0.5),
            share: width.min(1.0),
            pattern: PenPattern {
                every: 0.0,
                dash: 0.0,
                scale: 0.0,
            },
        }
    }

    /// The pen that draws `pattern` along lines whose mesh has `scale` pixels in a unit. Dashes of less
    /// than two pixels with their gap are a fainter line: a pixel would show none of them.
    pub(crate) fn patterned(mut self, pattern: LinePattern, scale: f64) -> Self {
        let width = f64::from(self.half_width) * 2.0;
        let (dash, facing) = match pattern.mark() {
            LineMark::Dash(on) => (on / pattern.every(), 1.0),
            LineMark::ArrowBack => (0.0, -1.0),
            _ => (0.0, 1.0),
        };
        let every = pattern.every() * width;
        if dash > 0.0 && every < 2.0 {
            self.share *= dash as f32;
            return self;
        }
        self.pattern = PenPattern {
            // Within what the shader divides a length by.
            every: (every / scale).clamp(1e-20, 1e30) as f32 * facing,
            // Nothing is an arrow to the shader, and a dash of next to nothing is none.
            dash: if dash > 0.0 {
                (dash as f32).max(1e-6)
            } else {
                0.0
            },
            scale: scale as f32,
        };
        self
    }

    /// The one of the edge of an area, whose triangles colour the pixels they hold the centre of:
    /// it smooths the half pixel past them and is no wider.
    pub(crate) const fn of_edge(color: [f32; 3]) -> Self {
        Self {
            color,
            half_width: 0.0,
            share: 1.0,
            pattern: PenPattern {
                every: 0.0,
                dash: 0.0,
                scale: 0.0,
            },
        }
    }

    pub(crate) const fn has_pattern(&self) -> bool {
        self.pattern.every != 0.0
    }

    /// The pattern as `LineMeshUniforms` has it.
    pub(crate) const fn pattern(self) -> [f32; 3] {
        let PenPattern { every, dash, scale } = self.pattern;
        [every, dash, scale]
    }

    pub(crate) const fn color(self) -> [f32; 3] {
        self.color
    }

    pub(crate) const fn half_width(self) -> f32 {
        self.half_width
    }

    pub(crate) const fn share(self) -> f32 {
        self.share
    }

    /// How far past the points the colour goes: over the half pixel an edge is smoothed over.
    pub(crate) const fn reach(self) -> f32 {
        self.half_width + 0.5
    }
}

/// A gradient over a grid of coloured points, as `gradient_patches.wgsl` takes it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GradientPatches {
    /// Where the first of its points stands among the stops of the segment.
    pub(crate) first_stop: u32,
    /// The points in a row and in a column, two or more each.
    pub(crate) columns: u16,
    pub(crate) rows: u16,
    /// The steps along a side of each patch.
    pub(crate) steps: u32,
    /// `1.0` where the sides of the grid run clockwise around it in device pixels, by rows, and
    /// `-1.0` where they do not.
    pub(crate) facing: f32,
    /// How its colours are encoded, as `gradientEncoding` answers.
    pub(crate) encoding: u32,
    /// The range its colours keep in straight sRGB.
    pub(crate) low: [f32; 3],
    pub(crate) high: [f32; 3],
}

impl GradientPatches {
    /// The vertices of a patch, one strip.
    pub(crate) const fn vertices(&self) -> u32 {
        self.steps * (2 * self.steps + 4)
    }

    /// The patches there are.
    pub(crate) const fn count(&self) -> u32 {
        (self.columns as u32 - 1) * (self.rows as u32 - 1)
    }
}

impl ShaderFillPaint {
    /// The paint with the place of its first stop moved by `by`; `None` where `by` has no answer.
    pub(crate) fn with_first_stop(&self, by: impl Fn(u32) -> Option<u32>) -> Option<Self> {
        Some(match self {
            Self::Gradient(gradient) => Self::Gradient(MeshGradient {
                first_stop: by(gradient.first_stop)?,
                ..*gradient
            }),
            Self::Patches(patches) => Self::Patches(GradientPatches {
                first_stop: by(patches.first_stop)?,
                ..*patches
            }),
            Self::Image(_) | Self::Program { .. } | Self::Mask { .. } | Self::Pen(_) => {
                self.clone()
            }
        })
    }
}

/// The tiles of a path in the path cache, and where they lie in the bounds of the fill.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedPath {
    pub(crate) slot: EntryId,
    pub(crate) generation: Generation,
    /// The length of a tile unit in the space of the bounds.
    pub(crate) unit: f32,
    /// How tile space leans against that space.
    pub(crate) lean: DrawnLean,
    /// Where the origin of tile space lies, from the origin of the bounds.
    pub(crate) origin: [f32; 2],
}

/// What a [`ShaderFill`] covers.
#[derive(Clone, Debug)]
pub(crate) enum ShaderFillGeometry {
    /// The rounded box of its bounds.
    Box,
    /// The triangles these indices of
    /// [`DrawSegment::gradient_mesh_indices`] draw: positions in the bounds,
    /// `0..=1` on each axis, whose coverage is the triangles' own.
    Mesh(Range<u32>),
    /// The triangles these indices of
    /// [`DrawSegment::textured_mesh_indices`] draw, whose vertices name the
    /// point the paint is read at (ADR-0457 §2).
    TexturedMesh {
        indices: Range<u32>,
        /// How a vertex colour combines with the sample; `None` for a mesh
        /// without colours, which draws the sample alone.
        blend: Option<VertexBlendMode>,
    },
    /// The tiles the path cache keeps at `slot`, whose pieces are its coverage (ADR-0555).
    Tiles(PlacedPath),
    /// The patches of a gradient over a grid of points, which lie in the bounds and are placed by
    /// the vertex stage (ADR-0571).
    Patches,
    /// The segments of a line mesh, whose points the line cache keeps at this place and the vertex
    /// stage makes quads of.
    Lines(LinePlace),
    /// The triangles of an area mesh, which the line cache keeps with its outline at this place.
    Area(LinePlace),
}

impl ShaderFillGeometry {
    /// The pipeline geometry an image or a program fills this by; `None` for the patches of a
    /// gradient, for lines and for areas, which have a pipeline of their own.
    pub(crate) const fn kind(&self) -> Option<ShaderGeometryKind> {
        Some(match self {
            Self::Box => ShaderGeometryKind::Quad,
            Self::Mesh(_) => ShaderGeometryKind::Mesh,
            Self::Tiles(_) => ShaderGeometryKind::Tiles,
            Self::TexturedMesh { .. } => ShaderGeometryKind::TexturedMesh,
            Self::Patches | Self::Lines(_) | Self::Area(_) => return None,
        })
    }

    /// The tiles it covers, where it is a path's.
    pub(crate) const fn tiles(&self) -> Option<&PlacedPath> {
        match self {
            Self::Tiles(placed) => Some(placed),
            Self::Box
            | Self::Mesh(_)
            | Self::TexturedMesh { .. }
            | Self::Patches
            | Self::Lines(_)
            | Self::Area(_) => None,
        }
    }

    /// Where the points it is drawn from are, where it is lines or an area.
    pub(crate) const fn lines(&self) -> Option<LinePlace> {
        match self {
            Self::Lines(place) | Self::Area(place) => Some(*place),
            Self::Box
            | Self::Mesh(_)
            | Self::TexturedMesh { .. }
            | Self::Patches
            | Self::Tiles(_) => None,
        }
    }

    /// How the vertex colours combine with the paint, of a mesh that has any.
    pub(crate) const fn vertex_blend(&self) -> Option<VertexBlendMode> {
        match self {
            Self::TexturedMesh { blend, .. } => *blend,
            Self::Box
            | Self::Mesh(_)
            | Self::Tiles(_)
            | Self::Patches
            | Self::Lines(_)
            | Self::Area(_) => None,
        }
    }

    /// The geometry with its range `by` each of its ends and the first of the
    /// two bases for a [`Self::Mesh`], the second for a
    /// [`Self::TexturedMesh`]; `None` where `by` has no answer.
    pub(crate) fn rebased(
        &self,
        bases: [u32; 2],
        by: impl Fn(u32, u32) -> Option<u32>,
    ) -> Option<Self> {
        let [mesh, textured] = bases;
        let moved =
            |indices: &Range<u32>, base| Some(by(indices.start, base)?..by(indices.end, base)?);
        Some(match self {
            Self::Box => Self::Box,
            Self::Patches => Self::Patches,
            Self::Tiles(placed) => Self::Tiles(*placed),
            Self::Lines(place) => Self::Lines(*place),
            Self::Area(place) => Self::Area(*place),
            Self::Mesh(indices) => Self::Mesh(moved(indices, mesh)?),
            Self::TexturedMesh { indices, blend } => Self::TexturedMesh {
                indices: moved(indices, textured)?,
                blend: *blend,
            },
        })
    }
}

/// The pass a [`ShaderFill`] is drawn in. One run holds fills of one kind.
///
/// An image shader or a program has pipelines for one sample alone, so its fills leave a pass
/// that draws the edges of triangles at four: a pass more costs a frame less than another
/// pipeline of each program does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FillPass {
    /// A pass of one sample, beside any run that asks no more of it.
    Shared,
    /// A pass with a depth attachment, whose every draw takes a step of its own
    /// (ADR-0481 §4), beside fills alone.
    Stepped,
    /// Passes of its own: its blend keeps its coverage apart.
    Own,
}

/// One draw of an image shader or of a fragment program.
#[derive(Clone, Debug)]
pub(crate) struct ShaderFill {
    pub(crate) paint: ShaderFillPaint,
    /// `[x, y, width, height]` in local coordinates.
    pub(crate) bounds: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) corner_radii_y: [f32; 4],
    /// The linear part of the local transform, `[m00, m10, m01, m11]`.
    pub(crate) transform: [f32; 4],
    /// Where the origin of the bounds lands, in device pixels.
    pub(crate) translate: [f32; 2],
    pub(crate) opacity: f32,
    pub(crate) blend: BlendMode,
    pub(crate) scissor: ScissorRect,
    /// The slot that cuts it, which its uniform carries as a tessellated
    /// batch's does.
    pub(crate) clip: ClipSlot,
    pub(crate) geometry: ShaderFillGeometry,
    /// Whether it covers every pixel it writes whole, so that its colour needs no coverage
    /// beside it under a blend that keeps the two apart ([`Self::under`]).
    pub(crate) whole_pixels: bool,
    /// Whether nothing but its scissor cuts it: by the clip it is recorded under ([`Self::under`]), and
    /// then by where it lies in it (`DrawSegment::name_what_cuts`).
    pub(crate) is_unclipped: bool,
    /// Whether it is a stroke whose triangles overlap, which takes a depth
    /// step of its own (ADR-0481 §1).
    pub(crate) single_coverage: SingleCoverage,
}

impl ShaderFill {
    /// The fill under a chain of the form `clip`, by its scissor and its slot: whether it covers
    /// whole pixels, told of a fill whose blend keeps its coverage apart alone. A mask does, and a
    /// box with square corners on the device grid, whose scissor is cut to it, each where no clip
    /// but a scissor cuts it.
    ///
    /// Another clip may answer otherwise, so a recording that is entered under one asks again.
    pub(crate) fn under(mut self, clip: ClipForm) -> Self {
        self.whole_pixels = false;
        self.is_unclipped = matches!(clip, ClipForm::Unclipped | ClipForm::Scissor);
        if !matches!(
            self.blend.coverage_class(),
            CoverageClass::Saturating | CoverageClass::Replacing | CoverageClass::Masking
        ) || !self.is_unclipped
        {
            return self;
        }
        if self.is_mask() {
            // Its shader gives it no edge: the clip of the layer it masks is its edge.
            self.whole_pixels = true;
        } else if let Some(pixels) = self.pixels_of_its_box() {
            // The quad reaches past the box, where the blend would write no colour over the target.
            self.whole_pixels = true;
            self.scissor = Some(self.scissor.map_or(pixels, |cut| cut.intersection(pixels)));
        }
        self
    }

    /// Its pixels where it is a box with square corners on the device grid, which covers each of
    /// them whole and no other.
    fn pixels_of_its_box(&self) -> Option<RootRect> {
        let square = [self.corner_radii, self.corner_radii_y] == [[0.0; 4]; 2];
        if !square || !matches!(self.geometry, ShaderFillGeometry::Box) {
            return None;
        }
        let [_, _, width, height] = self.bounds;
        let local = [0.0, 0.0, width, height];
        let (geometry, ink) = sdf_box_bounds(local, self.transform, self.translate, 0.0)?;
        let [left, top, right, bottom] = geometry;
        (geometry == ink).then(|| {
            RootRect::new(
                left as i64,
                top as i64,
                (right - left) as u32,
                (bottom - top) as u32,
            )
        })
    }

    /// The bytes it holds on the heap beside the pixels of its images.
    pub(crate) fn heap_bytes(&self) -> usize {
        match &self.paint {
            ShaderFillPaint::Image(_)
            | ShaderFillPaint::Gradient(_)
            | ShaderFillPaint::Patches(_)
            | ShaderFillPaint::Pen(_) => 0,
            ShaderFillPaint::Program { shader, .. } | ShaderFillPaint::Mask { shader, .. } => {
                shader.uniform_bytes().len()
            }
        }
    }

    /// Whether the fill masks its target.
    pub(crate) const fn is_mask(&self) -> bool {
        matches!(self.paint, ShaderFillPaint::Mask { .. })
    }

    /// How the fill is drawn.
    pub(crate) fn pass(&self) -> FillPass {
        let blends_in_place = match self.blend.coverage_class() {
            CoverageClass::Absorbing => true,
            CoverageClass::Saturating | CoverageClass::Replacing | CoverageClass::Masking => {
                self.whole_pixels
            }
            CoverageClass::Advanced => false,
        };
        if !blends_in_place {
            FillPass::Own
        } else if self.single_coverage == SingleCoverage::Required {
            FillPass::Stepped
        } else {
            FillPass::Shared
        }
    }
}

/// One vertex of [`ShaderFillGeometry::TexturedMesh`], as `vs_textured_mesh`
/// of `image_shader.wgsl` and `mesh_gradient.wgsl` and of
/// `fragment_program_vertices.wgsl` read it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct TexturedMeshVertex {
    /// Where the vertex lies in the fill's bounds, `0..=1` on each axis.
    pub(crate) unit: [f32; 2],
    /// Where the paint is read: for an image, in local coordinates from the origin of the bounds;
    /// for a gradient, in its box; for a program, its `uv`.
    pub(crate) shader_point: [f32; 2],
    /// The vertex colour, premultiplied; white where the mesh has none.
    pub(crate) color: [f32; 4],
}

impl DrawSegment {
    /// Appends a mesh in unit-square coordinates and returns the range of
    /// [`Self::gradient_mesh_indices`] that draws it, or `None` when the
    /// recording budget refused it (the refusal is recorded on the budget).
    pub(crate) fn append_gradient_mesh(
        &mut self,
        vertices: impl ExactSizeIterator<Item = [f32; 2]>,
        indices: &[u32],
    ) -> Option<Range<u32>> {
        let drawn = append_mesh(
            &mut self.budget,
            (&mut self.gradient_mesh_vertices, "gradient mesh vertices"),
            (&mut self.gradient_mesh_indices, "gradient mesh indices"),
            vertices,
            indices,
        );
        self.note_refusal(drawn)
    }

    /// [`Self::append_gradient_mesh`] of the vertices of
    /// [`ShaderFillGeometry::TexturedMesh`].
    pub(crate) fn append_textured_mesh(
        &mut self,
        vertices: impl ExactSizeIterator<Item = TexturedMeshVertex>,
        indices: &[u32],
    ) -> Option<Range<u32>> {
        let drawn = append_mesh(
            &mut self.budget,
            (&mut self.textured_mesh_vertices, "textured mesh vertices"),
            (&mut self.textured_mesh_indices, "textured mesh indices"),
            vertices,
            indices,
        );
        self.note_refusal(drawn)
    }

    /// `drawn`, with the budget's error kept as the segment's when it is none.
    fn note_refusal(&mut self, drawn: Option<Range<u32>>) -> Option<Range<u32>> {
        if drawn.is_none() && self.record_error.is_none() {
            self.record_error = self.budget.error();
        }
        drawn
    }

    /// Records the fills `range`, under `clip` already, in a run for each stretch of them that is
    /// drawn alike: the clip they come from may have told them apart otherwise.
    pub(crate) fn record_fills(
        &mut self,
        range: Range<usize>,
        clip: &ClipChain,
        ink: Option<PixelBox>,
    ) {
        if self.budget.error().is_some() {
            return;
        }
        let mut rest = range.clone();
        while !rest.is_empty() {
            let fills = &self.shader_fills[rest.clone()];
            let alike = fills
                .iter()
                .take_while(|fill| fill.pass() == fills[0].pass())
                .count();
            let stretch = rest.start..rest.start + alike;
            rest.start = stretch.end;
            // What a part of them reaches is measured as the segment is sealed.
            let ink = ink.filter(|_| stretch == range);
            self.record_measured_run(DrawRun::ShaderFill(stretch), clip, ink);
        }
    }

    /// The tiles its images and programs over paths draw.
    pub(crate) fn tiled_shader_fills(&self) -> impl Iterator<Item = &PlacedPath> {
        self.shader_fills
            .iter()
            .filter_map(|fill| fill.geometry.tiles())
    }

    /// How `run` is drawn where it holds fills, which are all drawn alike.
    pub(crate) fn fill_pass(&self, run: &DrawRun) -> Option<FillPass> {
        match run {
            DrawRun::ShaderFill(range) => self.shader_fills.get(range.start).map(ShaderFill::pass),
            _ => None,
        }
    }
}

/// Appends `vertices` and `indices`, moved past what the arenas hold, and
/// returns the range the indices take; `None` where the budget refuses them.
fn append_mesh<V: Copy>(
    budget: &mut RecordingBudget,
    (held_vertices, vertices_named): (&mut BudgetVec<V>, &'static str),
    (held_indices, indices_named): (&mut BudgetVec<u32>, &'static str),
    vertices: impl ExactSizeIterator<Item = V>,
    indices: &[u32],
) -> Option<Range<u32>> {
    // Indices address the whole arena as `u32`; a mesh past that is refused, not wrapped.
    let base = held_vertices.len();
    let start = held_indices.len();
    let end = start.saturating_add(indices.len());
    for (resource, requested) in [
        (vertices_named, base.saturating_add(vertices.len())),
        (indices_named, end),
    ] {
        if u32::try_from(requested).is_err() {
            budget.record_error(RecordError::Limit {
                resource,
                requested,
                limit: u32::MAX as usize,
            });
            return None;
        }
    }
    let base = base as u32;
    held_vertices.extend(budget, vertices);
    held_indices.extend(budget, indices.iter().map(|&index| index + base));
    if budget.error().is_some() {
        return None;
    }
    Some(start as u32..end as u32)
}

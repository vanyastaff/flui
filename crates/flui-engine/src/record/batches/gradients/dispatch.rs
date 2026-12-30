//! The route of a shader paint over a shape or a path: an image or a program goes to the shader
//! fills, a gradient or a colour becomes one gradient instance, in the open segment or in one of
//! its own beside it.

use std::ops::Range;

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, Paint, Shader};

use super::{
    GRADIENT_STOPS_PER_SEGMENT, MAX_GRADIENT_STOPS, ShaderGeometry, admits_gradient,
    geometry::{GradientKind, PackedGeometry, packed_geometry, survives_f32},
};
use crate::{
    device::samples::SingleCoverage,
    error::GeometryError,
    record::{
        batches::{
            DrawBatcher, RecordTarget,
            shader_fills::{program_over, unit_in},
        },
        clip_geometry::ValidatedAffine,
        command_ir::{
            AdvancedShapeOp, DrawItem, DrawRun, DrawSegment, GradientForm, RecordError,
            ShaderFillPaint,
        },
        effects::gradient::{GradientShape, pack_gradient_flags, weighted_mode_flags},
        instancing::{
            InstanceBatch, LinearGradientInstance, RadialGradientInstance, SweepGradientInstance,
        },
        ramps::PackedRamp,
        state_stack::{Fitted, GpuStateStack},
    },
    shaders::keys::lays_a_mask,
};

/// Bit 31 of an instance's stop-count word: the instance covers a mesh, or a box of whole pixels, so
/// its rounded box contributes no edge (`gradientEdgeCoverage` in
/// `include/coverage.wgsl`). Stop counts never reach it: they are at most
/// [`MAX_GRADIENT_STOPS`].
const GRADIENT_MESH_BIT: u32 = 1 << 31;

struct GradientCoverage {
    corner_radii: [f32; 4],
    corner_radii_y: [f32; 4],
    stop_word: u32,
    form: GradientForm,
}

/// The corner radii and stop-count word an instance of `geometry` carries,
/// and the mesh range its run draws. A mesh enters `segment` in the
/// instance's unit-square coordinates, the space its quad corners use. `has_no_edge`: a box ends
/// between pixels, so nothing of it is smoothed.
///
/// `None` when the recording budget refused the mesh.
fn gradient_coverage(
    segment: &mut DrawSegment,
    geometry: ShaderGeometry<'_>,
    bounds: Rect<f64>,
    stop_count: u32,
    has_no_edge: bool,
) -> Option<GradientCoverage> {
    match geometry {
        ShaderGeometry::RoundedBox { radii_x, radii_y } => Some(GradientCoverage {
            corner_radii: radii_x,
            corner_radii_y: radii_y,
            stop_word: if has_no_edge {
                stop_count | GRADIENT_MESH_BIT
            } else {
                stop_count
            },
            form: if has_no_edge {
                GradientForm::WholePixels
            } else {
                GradientForm::Box
            },
        }),
        ShaderGeometry::Mesh { positions, indices } => {
            let unit = positions.iter().map(|&position| unit_in(bounds, position));
            let mesh = segment.append_gradient_mesh(unit, indices)?;
            Some(GradientCoverage {
                corner_radii: [0.0; 4],
                corner_radii_y: [0.0; 4],
                stop_word: stop_count | GRADIENT_MESH_BIT,
                form: GradientForm::Mesh(mesh),
            })
        }
    }
}

/// Checked indexing for the immutable table; failures remain authoritative at seal.
fn reserve_gradient_stops(segment: &mut DrawSegment, stops: &PackedRamp) -> Option<u32> {
    if stops.len() > MAX_GRADIENT_STOPS {
        segment.record_limit("gradient stops per draw", stops.len(), MAX_GRADIENT_STOPS);
        return None;
    }
    let current_len = segment.current_gradient_stops.len();
    let is_indexed =
        (current_len.checked_add(stops.len())).is_some_and(|total| u32::try_from(total).is_ok());
    if !is_indexed {
        let total = current_len.saturating_add(stops.len());
        segment.record_limit("gradient stops per segment", total, u32::MAX as usize);
        return None;
    }
    Some(current_len as u32)
}

/// Where a gradient over a box lands, every number of it one its instance can carry.
struct PlacedGradient {
    /// `None` for one colour.
    packed: Option<PackedGeometry>,
    device_bounds: Rect<f64>,
    /// The device pixels the box covers, turned or not.
    pixels: f64,
}

impl PlacedGradient {
    /// `shader` over `bounds` under the transform of `state`; `None` where the transform leaves
    /// the box no area.
    ///
    /// The box is mapped in `f64` and the instance carries `f32`: a finite box on the device does
    /// not mean that each coefficient survives the narrowing, since a huge scale can be cancelled
    /// by a tiny box.
    fn try_new(
        shader: &Shader,
        bounds: Rect<f64>,
        state: &GpuStateStack,
    ) -> Result<Option<Self>, GeometryError> {
        let packed = packed_geometry(shader, bounds)?;
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        let (across, down) = (matrix.x_axis.truncate(), matrix.y_axis.truncate());
        all_survive_f32(
            &[
                across.x,
                across.y,
                down.x,
                down.y,
                matrix.w_axis.x,
                matrix.w_axis.y,
            ],
            "gradient affine coefficient",
        )?;
        let Some(device_bounds) = ValidatedAffine::try_new(matrix)?.map_bounds(bounds)? else {
            return Ok(None);
        };
        let origin = matrix * glam::dvec4(bounds.left(), bounds.top(), 0.0, 1.0);
        all_survive_f32(&[origin.x, origin.y], "gradient rebased origin")?;
        Ok(Some(Self {
            packed,
            device_bounds,
            pixels: bounds.width() * bounds.height() * across.cross(down).z.abs(),
        }))
    }
}

fn all_survive_f32(values: &[f64], context: &'static str) -> Result<(), GeometryError> {
    if values.iter().all(|&value| survives_f32(value)) {
        Ok(())
    } else {
        Err(GeometryError::Unrepresentable { context })
    }
}

/// One gradient over a shape, ready for the segment it is drawn in.
struct GradientDraw<'a> {
    state: &'a GpuStateStack,
    bounds: Rect<f64>,
    packed: PackedGeometry,
    ramp: &'a PackedRamp,
    geometry: ShaderGeometry<'a>,
    /// Whether the geometry is a box that ends between pixels, with no corner cut off.
    ends_on_pixels: bool,
    single_coverage: SingleCoverage,
}

impl GradientDraw<'_> {
    /// Adds the stops, the instance and its run to `segment`, whose clip table holds the clip of
    /// the state at `clip_id`: the caller interned it, since it is the one that can seal. Whether it
    /// did: a refused draw leaves its failure on the segment instead.
    fn record(&self, segment: &mut DrawSegment, clip_id: u32, blend: BlendMode) -> bool {
        if segment.recording_result().is_err() {
            return false;
        }
        let Some(stop_offset) = reserve_gradient_stops(segment, self.ramp) else {
            return false;
        };
        // Under the modes a box without an edge is worth a form of its own (`lays_a_mask`): under one that
        // folds coverage, one call takes boxes with an edge and without.
        let has_no_edge =
            self.ends_on_pixels && self.packed.colours_every_point() && lays_a_mask(blend);
        let Some(coverage) = gradient_coverage(
            segment,
            self.geometry,
            self.bounds,
            self.ramp.count(),
            has_no_edge,
        ) else {
            return false;
        };
        (self.ramp).append_to(&mut segment.current_gradient_stops, &mut segment.budget);

        let shape = GradientShape {
            size: [self.bounds.width() as f32, self.bounds.height() as f32],
            corner_radii: coverage.corner_radii,
            corner_radii_y: coverage.corner_radii_y,
            stop_count: coverage.stop_word,
            stop_offset,
            clip_id,
            flags: pack_gradient_flags(self.packed.tile_mode, self.ramp.encoding())
                | weighted_mode_flags(blend),
            matrix: glam::DMat4::from_cols_array(&self.state.current_transform_matrix().m),
            origin: [self.bounds.left(), self.bounds.top()],
        };
        let geometry = self.packed.geometry;
        let budget = &mut segment.budget;
        let (runs, run) = match self.packed.kind {
            GradientKind::Linear => {
                let instance = LinearGradientInstance::new(&shape, geometry);
                let added = add_instance(&mut segment.linear_gradient_batch, budget, instance);
                (
                    &mut segment.linear_gradient_runs,
                    DrawRun::LinearGradient(added),
                )
            }
            GradientKind::Radial => {
                let instance = RadialGradientInstance::new(&shape, geometry, self.packed.focal);
                let added = add_instance(&mut segment.radial_gradient_batch, budget, instance);
                (
                    &mut segment.radial_gradient_runs,
                    DrawRun::RadialGradient(added),
                )
            }
            GradientKind::Sweep => {
                let instance = SweepGradientInstance::new(&shape, geometry);
                let added = add_instance(&mut segment.sweep_gradient_batch, budget, instance);
                (
                    &mut segment.sweep_gradient_runs,
                    DrawRun::SweepGradient(added),
                )
            }
        };
        DrawSegment::push_gradient_run(
            budget,
            runs,
            self.state.current_scissor(),
            blend,
            coverage.form,
            self.single_coverage,
        );
        segment.record_run(run, self.state.clip_chain_ref());
        true
    }

    /// Records the gradient in the open segment, for a mode the device draws in place.
    ///
    /// A segment's stops are one texture at replay, whose rows no device keeps below
    /// [`GRADIENT_STOP_TABLE_ROWS`](super::GRADIENT_STOP_TABLE_ROWS): a draw that would overflow
    /// them opens the next segment instead.
    fn record_in_place(&self, target: &mut RecordTarget<'_>, blend: BlendMode) {
        let held = target.segment.current_gradient_stops.len();
        if held.saturating_add(self.ramp.len()) > GRADIENT_STOPS_PER_SEGMENT {
            target.seal();
        }
        let clip_id = DrawBatcher::intern_state_clip(target, self.state);
        self.record(target.segment, clip_id, blend);
    }

    /// Records the gradient alone in a segment that replay mixes with a copy of what is under
    /// `device_bounds`. The open segment is sealed first, so what it draws is in the copy.
    ///
    /// The segment of its own charges the frame budget like any other: it hands its charges and
    /// first failure back, so a refused gradient fails the frame and every advanced draw counts
    /// toward one cap. Its clip table starts empty, so the clip is admitted without a seal.
    fn record_apart(
        &self,
        target: &mut RecordTarget<'_>,
        mode: BlendMode,
        device_bounds: Rect<f64>,
    ) {
        target.seal();
        let (isolated, recorded) = target.segment.record_sibling(|isolated| {
            let clip_id = if self.state.has_sdf_clip() {
                (isolated.clip_table)
                    .intern(self.state.active_clip())
                    .unwrap_or(0)
            } else {
                0
            };
            self.record(isolated, clip_id, BlendMode::SrcOver)
        });
        if !recorded {
            return;
        }
        target.push_apart(DrawItem::AdvancedShape(AdvancedShapeOp {
            segment: isolated.seal(),
            mode,
            device_bounds,
            stage: None,
        }));
    }
}

/// Adds `instance` to `batch` and names the place it took.
fn add_instance<T: bytemuck::Pod>(
    batch: &mut InstanceBatch<T>,
    budget: &mut crate::record::budget::RecordingBudget,
    instance: T,
) -> Range<usize> {
    let _ = batch.add_budgeted(budget, instance);
    batch.len().saturating_sub(1)..batch.len()
}

impl DrawBatcher {
    /// Records the shader of `paint` over `geometry`: the rounded box of a filled rectangle,
    /// rounded rectangle or circle, or the mesh of a tessellated path.
    ///
    /// `true` when the shader was handled, an error or nothing to draw included; `false` when the
    /// caller fills with the paint's colour instead. [`Self::shades_with_gradient_pipeline`]
    /// answers the same question before a caller tessellates.
    ///
    /// Under a mode the device draws in place
    /// ([`BlendSources::draws_in_place`](crate::shaders::keys::BlendSources::draws_in_place)) the
    /// instance joins the open segment and its run carries the mode, which keys the pipeline.
    /// Under another it is a [`DrawItem::AdvancedShape`] of its own.
    ///
    /// The edge of a rounded box is analytic. A mesh's coverage is its triangles, smoothed by the
    /// four-sample pass it draws in (ADR-0454 §2). `bounds` is the box of the geometry in the
    /// draw's own coordinates, and a mesh lies inside it. The style of `paint` is the caller's: a
    /// rounded box is a fill, a mesh is whatever outline the caller tessellated.
    pub(crate) fn dispatch_shader(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        paint: &Paint,
        geometry: ShaderGeometry<'_>,
    ) -> bool {
        if target.segment.recording_result().is_err() {
            return true;
        }
        let Some(shader) = &paint.shader else {
            return false;
        };
        let empty_mesh = matches!(
            geometry,
            ShaderGeometry::Mesh { indices, .. }
                if indices.is_empty() || bounds.width() <= 0.0 || bounds.height() <= 0.0
        );

        // A box's coverage goes through the grid (ADR-0425 §4). A gradient's points and an
        // image shader's matrix are local coordinates that each carrier computes against the
        // box it is handed, and a fragment program is told the box its `uv` spans, so stops,
        // texels and `uv` stay where they were recorded while the box takes its fitted edges.
        // A mesh has no edge parallel to an axis.
        let recorded = bounds;
        let fitted = match geometry {
            ShaderGeometry::RoundedBox { .. } => state.fit_edges(bounds).ok(),
            ShaderGeometry::Mesh { .. } => None,
        };
        let bounds = fitted.as_ref().map_or(bounds, Fitted::local);

        let fill = match shader {
            Shader::Image(image) => Some(ShaderFillPaint::Image(image.clone())),
            Shader::Fragment(program) => Some(program_over(bounds, recorded, program)),
            _ => None,
        };
        if let Some(fill) = fill {
            if !empty_mesh {
                Self::dispatch_shader_fill(target.segment, state, bounds, paint, geometry, fill);
            }
            return true;
        }

        if !admits_gradient(target.segment, shader) || empty_mesh {
            return true;
        }
        let placed = match PlacedGradient::try_new(shader, bounds, state) {
            Ok(Some(placed)) => placed,
            Ok(None) => return true,
            Err(error) => {
                (target.segment.budget).record_error(RecordError::Geometry(error));
                return true;
            }
        };
        // The paint's alpha scales the shader as it scales an image shader or a fragment program
        // (`ShaderFill::opacity`); scaling each stop's alpha is exact in every interpolation
        // space.
        let opacity = paint.color.alpha_f32();
        let budget = &target.segment.budget;
        let Some(ramp) = (target.ramps).pack(shader, opacity, placed.pixels, budget) else {
            return false;
        };
        let draw = GradientDraw {
            state,
            bounds,
            packed: placed.packed.unwrap_or(PackedGeometry::ONE_COLOR),
            ramp: &ramp,
            geometry,
            ends_on_pixels: fitted.is_some()
                && matches!(geometry, ShaderGeometry::RoundedBox { radii_x, .. } if radii_x == [0.0; 4]),
            single_coverage: match geometry {
                ShaderGeometry::Mesh { .. } => {
                    Self::classify_tessellated_coverage(paint, state, target.blends)
                }
                ShaderGeometry::RoundedBox { .. } => SingleCoverage::NotNeeded,
            },
        };
        if target.blends.draws_in_place(paint.blend_mode) {
            draw.record_in_place(target, paint.blend_mode);
        } else {
            draw.record_apart(target, paint.blend_mode, placed.device_bounds);
        }
        true
    }

    /// Whether [`Self::dispatch_shader`] paints `paint` through a gradient
    /// pipeline rather than declining it to the solid route, so a caller can
    /// decide before tessellating for it.
    pub(in crate::record::batches) fn shades_with_gradient_pipeline(paint: &Paint) -> bool {
        let Some(shader) = &paint.shader else {
            return false;
        };
        match shader {
            Shader::Solid { .. }
            | Shader::Fragment(_)
            | Shader::LinearGradient { .. }
            | Shader::RadialGradient { .. }
            | Shader::SweepGradient { .. } => true,
            Shader::Image(img) => img.image.is_some(),
            _ => false,
        }
    }
}

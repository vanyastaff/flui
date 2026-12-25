//! Recording a subtree apart from the frame: a material's captured picture, and a
//! `MeshSurfaceLayer`'s subtree, which the scene walk diverts into an offscreen a later
//! `Scene3d` of the frame samples (ADR-0438).

use flui_foundation::geometry::Matrix4;
use flui_layer::MeshSurfaceLayer;
use flui_painting::scene3d::{MAX_SURFACE_DEPTH, MeshSurfaceId};
use rustc_hash::FxHashMap;

use super::{FramePainter, GpuStateStack, LayerCompositor};
use crate::record::command_ir::{DrawItem, DrawSegment};
use crate::record::spatial::IsolatedSurface;

/// The largest side, in texels, of an offscreen a surface records into, as a captured
/// picture's is clamped (`painter::scene3d`).
const MAX_SURFACE_TEXELS: f64 = 4096.0;

/// What a recording apart from the frame replaced, which closing it puts back.
pub(crate) struct OpenIsolation {
    segment: Box<DrawSegment>,
    order: Vec<DrawItem>,
    size: (u32, u32),
    state: GpuStateStack,
    compositor: LayerCompositor,
    suppressed: usize,
    capturing: bool,
}

/// The mesh surfaces of the frame being recorded: the ones the walk is inside, innermost
/// last, and the recorded ones no scene has taken yet.
#[derive(Default)]
pub(crate) struct MeshSurfaces {
    open: Vec<OpenMeshSurface>,
    recorded: FxHashMap<MeshSurfaceId, IsolatedSurface>,
}

struct OpenMeshSurface {
    id: MeshSurfaceId,
    isolation: OpenIsolation,
}

impl MeshSurfaces {
    /// Whether the walk is inside a mesh surface's subtree.
    pub(crate) fn is_recording(&self) -> bool {
        !self.open.is_empty()
    }

    /// The frame's state, layers and size where the outermost open surface
    /// began: what stands in the frame's device pixels while the walk records
    /// inside a surface. `None` outside every surface.
    pub(crate) fn frame_outside(&self) -> Option<(&GpuStateStack, &LayerCompositor, (u32, u32))> {
        self.open.first().map(|surface| {
            let isolation = &surface.isolation;
            (&isolation.state, &isolation.compositor, isolation.size)
        })
    }
}

impl FramePainter {
    /// Starts recording apart from the frame, into a `width` x `height` offscreen, from a fresh
    /// transform, clip and opacity; [`Self::close_isolation`] finishes it.
    pub(crate) fn open_isolation(&mut self, width: u32, height: u32) -> OpenIsolation {
        let (mut state, mut compositor) = self
            .batcher
            .isolated_state
            .pop()
            .unwrap_or_else(|| (GpuStateStack::new(), LayerCompositor::new()));
        state.reset();
        compositor.reset();
        OpenIsolation {
            segment: self.take_current_segment(),
            order: std::mem::take(&mut self.draw_order),
            size: std::mem::replace(&mut self.size, (width, height)),
            state: std::mem::replace(&mut self.state, state),
            compositor: std::mem::replace(&mut self.compositor, compositor),
            suppressed: std::mem::replace(&mut self.suppressed_layer_depth, 0),
            capturing: std::mem::replace(&mut self.capturing, false),
        }
    }

    /// Finishes the recording `open` started, puts the frame's recording back, and answers
    /// what was recorded.
    pub(crate) fn close_isolation(&mut self, open: OpenIsolation) -> IsolatedSurface {
        let (width, height) = self.size;
        let (segment, items) = self.restore_isolation(open, true);
        IsolatedSurface {
            items,
            final_segment: segment.seal_boxed(),
            width,
            height,
        }
    }

    /// Drops the recording `open` started and puts the frame's recording back: the cleanup of
    /// a recording a panic left open.
    pub(crate) fn abandon_isolation(&mut self, open: OpenIsolation) {
        let _discarded = self.restore_isolation(open, false);
    }

    /// Puts back what `open` replaced and answers the sub-recording's segment and items. The
    /// parent segment takes the sub-segment's budget when `keep_budget` (a finished
    /// recording spent from the frame's budget).
    fn restore_isolation(
        &mut self,
        open: OpenIsolation,
        keep_budget: bool,
    ) -> (Box<DrawSegment>, Vec<DrawItem>) {
        let OpenIsolation {
            mut segment,
            order,
            size,
            state,
            compositor,
            suppressed,
            capturing,
        } = open;
        if keep_budget {
            segment.budget = self.current_segment.budget.clone();
        }
        let sub_segment = std::mem::replace(&mut self.current_segment, segment);
        let items = std::mem::replace(&mut self.draw_order, order);
        self.size = size;
        let mut sub_state = std::mem::replace(&mut self.state, state);
        let mut sub_compositor = std::mem::replace(&mut self.compositor, compositor);
        self.suppressed_layer_depth = suppressed;
        self.capturing = capturing;
        sub_state.recycle_frame_clips();
        sub_state.reset();
        sub_compositor.reset();
        if self.batcher.isolated_state.len() < 4 {
            self.batcher
                .isolated_state
                .push((sub_state, sub_compositor));
        }
        (sub_segment, items)
    }

    /// Opens `layer`'s subtree as the surface its id names: what the walk records until
    /// [`Self::end_mesh_surface`] goes to an offscreen of the layer's bounds at the device
    /// scale the layer stands under, and from the bounds' origin. Answers `false`, recording
    /// nothing and opening nothing, for bounds that cover no texel or a transform that is not
    /// finite, and past [`MAX_SURFACE_DEPTH`] surfaces nested in one another.
    pub(crate) fn begin_mesh_surface(&mut self, layer: &MeshSurfaceLayer) -> bool {
        if self.mesh_surfaces.open.len() >= usize::from(MAX_SURFACE_DEPTH) {
            return false;
        }
        let bounds = layer.bounds();
        let ctm = self.state.current_transform_matrix().m;
        // The device length of a logical unit along each axis of the layer's space.
        let scale_x = ctm[0].hypot(ctm[1]);
        let scale_y = ctm[4].hypot(ctm[5]);
        let texels = |logical: f64, scale: f64| {
            let texels = (logical * scale).round();
            (texels.is_finite() && texels >= 1.0).then(|| texels.min(MAX_SURFACE_TEXELS))
        };
        let (Some(width), Some(height)) = (
            texels(bounds.width(), scale_x),
            texels(bounds.height(), scale_y),
        ) else {
            return false;
        };
        let to_texels = Matrix4::scaling(width / bounds.width(), height / bounds.height(), 1.0)
            * Matrix4::translation(-bounds.left(), -bounds.top(), 0.0);
        if !to_texels.m.iter().all(|value| value.is_finite()) {
            return false;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "whole texel counts in 1..=4096"
        )]
        let isolation = self.open_isolation(width as u32, height as u32);
        self.transform(&to_texels);
        self.mesh_surfaces.open.push(OpenMeshSurface {
            id: layer.id(),
            isolation,
        });
        true
    }

    /// Closes the surface [`Self::begin_mesh_surface`] opened last and keeps its recording
    /// for the scene that names it. A second recording of one id in a frame replaces the
    /// first.
    pub(crate) fn end_mesh_surface(&mut self) {
        let Some(open) = self.mesh_surfaces.open.pop() else {
            debug_assert!(false, "BUG: a mesh surface closes only after it opened");
            return;
        };
        let recorded = self.close_isolation(open.isolation);
        if let Some(replaced) = self.mesh_surfaces.recorded.insert(open.id, recorded) {
            self.segment_pool.recycle_surface(replaced);
        }
    }

    /// The recording of the surface `id` in this frame, taken: a scene of the frame drawn
    /// after the surface's layer samples it. `None` when no layer of the frame recorded it
    /// before the scene asked, or another scene took it.
    pub(crate) fn take_mesh_surface(&mut self, id: MeshSurfaceId) -> Option<IsolatedSurface> {
        self.mesh_surfaces.recorded.remove(&id)
    }

    /// Ends a walk's mesh surfaces: closes, discarding, any a panic left open, outermost
    /// last, so the frame's own recording is current again, and gives back the recordings no scene
    /// took.
    pub(crate) fn end_mesh_surfaces(&mut self) {
        while let Some(open) = self.mesh_surfaces.open.pop() {
            self.abandon_isolation(open.isolation);
        }
        for (_, untaken) in self.mesh_surfaces.recorded.drain() {
            self.segment_pool.recycle_surface(untaken);
        }
    }
}

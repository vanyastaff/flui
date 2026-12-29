//! Recording a subtree apart from the frame: a material's captured picture, and a
//! `MeshSurfaceLayer`'s subtree, which the scene walk diverts into an offscreen a later
//! `Scene3d` of the frame samples (ADR-0438).

use flui_foundation::geometry::Matrix4;
use flui_layer::{MeshSurfaceLayer, Motion};
use flui_painting::scene3d::{MAX_SURFACE_DEPTH, MeshSurfaceId};
use rustc_hash::FxHashMap;

use super::{FramePainter, GpuStateStack, LayerCompositor, scene3d::max_surface_side};
use crate::record::command_ir::{DrawItem, DrawSegment};
use crate::record::spatial::IsolatedSurface;

/// What a recording apart from the frame replaced, which closing it puts back.
pub(crate) struct OpenIsolation {
    segment: Box<DrawSegment>,
    order: Vec<DrawItem>,
    size: (u32, u32),
    state: GpuStateStack,
    compositor: LayerCompositor,
    suppressed: usize,
    capture_window: Option<crate::record::cache::CaptureWindow>,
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
    /// Whether its scale follows a camera, or that of a surface around it does.
    is_zoomed: bool,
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
            capture_window: self.capture_window.take(),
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
            capture_window,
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
        self.capture_window = capture_window;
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
    /// [`Self::end_mesh_surface`] goes to an offscreen of the layer's bounds, its zoom times the device
    /// scale the layer stands under, and from the bounds' origin. Answers `false`, recording
    /// nothing and opening nothing, for bounds that cover no texel or a transform that is not
    /// finite, and past [`MAX_SURFACE_DEPTH`] surfaces nested in one another.
    pub(crate) fn begin_mesh_surface(&mut self, layer: &MeshSurfaceLayer) -> bool {
        if self.mesh_surfaces.open.len() >= usize::from(MAX_SURFACE_DEPTH) {
            return false;
        }
        let bounds = layer.bounds();
        let ctm = self.state.current_transform_matrix().m;
        let [zoom_x, zoom_y] = layer.zoom();
        // The device length of a logical unit along each axis of the layer's space, and how many
        // times as large the mesh shows it.
        let scale_x = ctm[0].hypot(ctm[1]) * zoom_x;
        let scale_y = ctm[4].hypot(ctm[5]) * zoom_y;
        let max_side = f64::from(max_surface_side(self));
        let texels = |logical: f64, scale: f64| {
            let texels = (logical * scale).round();
            (texels.is_finite() && texels >= 1.0).then(|| texels.min(max_side))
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
        // A magnified surface changes its size with the camera and no texel of it is a pixel, so its
        // glyphs are the distance fields of a moving transform, one slot of the atlas at every size.
        // So are those of a surface in it, whose scale changes with it.
        let is_zoomed = layer.zoom() != [1.0; 2]
            || (self.mesh_surfaces.open.last()).is_some_and(|around| around.is_zoomed);
        let motion = if is_zoomed {
            Motion::Moving
        } else {
            Motion::AtRest
        };
        self.state.concat(&to_texels, motion);
        self.mesh_surfaces.open.push(OpenMeshSurface {
            id: layer.id(),
            is_zoomed,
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

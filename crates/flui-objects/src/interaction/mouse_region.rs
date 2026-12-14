//! `RenderMouseRegion` — mouse hover/cursor hit-test proxy.

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::Value;
use flui_interaction::{
    events::Cursor,
    ids::DeviceId,
    pointer::{CursorRequest, HitTestBehavior, MouseRegionTarget, MouseTrackerAnnotation},
};
use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxDryLayoutContext, BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    traits::RenderBox,
};

/// A callback used by [`RenderMouseRegion`] widgets for enter, hover, and exit
/// events.
///
/// The callback itself must not be stored in `RenderMouseRegion`; widgets keep
/// it in the owner-local interaction lane and store only data-plane target IDs
/// in render state.
pub type MouseRegionCallback = std::rc::Rc<dyn Fn(DeviceId, Offset)>;

/// A single-child proxy that contributes mouse-tracker annotation and cursor
/// metadata to its hit-test entry.
#[derive(Clone)]
pub struct RenderMouseRegion {
    /// Owner-local mouse target delivering enter/hover/exit callbacks; the
    /// render object stores only this data-plane identity.
    mouse_target: Option<MouseRegionTarget>,
    cursor: CursorRequest,
    valid_for_mouse_tracker: bool,
    opaque: bool,
    behavior: HitTestBehavior,
    has_child: bool,
}

impl Default for RenderMouseRegion {
    fn default() -> Self {
        Self {
            mouse_target: None,
            cursor: CursorRequest::Defer,
            valid_for_mouse_tracker: true,
            opaque: true,
            behavior: HitTestBehavior::Opaque,
            has_child: false,
        }
    }
}

impl RenderMouseRegion {
    /// Creates an opaque mouse region with no callbacks and a deferring cursor.
    pub fn new() -> Self {
        Self::default()
    }

    /// The mouse-region target advertised for enter/hover/exit delivery.
    #[must_use]
    pub fn mouse_region_target(&self) -> Option<MouseRegionTarget> {
        self.mouse_target.clone()
    }

    /// Sets the owner-local mouse-region target.
    pub fn set_mouse_region_target(&mut self, target: Option<MouseRegionTarget>) {
        self.mouse_target = target;
    }

    /// Returns the active cursor.
    #[must_use]
    pub const fn cursor(&self) -> &CursorRequest {
        &self.cursor
    }

    /// Updates the active cursor; returns true when hit-test state changed.
    pub fn set_cursor(&mut self, cursor: CursorRequest) -> bool {
        if self.cursor == cursor {
            return false;
        }
        self.cursor = cursor;
        true
    }

    /// Whether this object should be considered by mouse tracking.
    #[must_use]
    pub const fn valid_for_mouse_tracker(&self) -> bool {
        self.valid_for_mouse_tracker
    }

    /// Updates mouse-tracker validity.
    pub fn set_valid_for_mouse_tracker(&mut self, valid: bool) -> bool {
        if self.valid_for_mouse_tracker == valid {
            return false;
        }
        self.valid_for_mouse_tracker = valid;
        true
    }

    /// Whether this region should block regions visually behind it.
    #[must_use]
    pub const fn opaque(&self) -> bool {
        self.opaque
    }

    /// Updates the opacity flag.
    pub fn set_opaque(&mut self, opaque: bool) -> bool {
        if self.opaque == opaque {
            return false;
        }
        self.opaque = opaque;
        true
    }

    /// Returns the hit-test behavior.
    #[must_use]
    pub const fn behavior(&self) -> HitTestBehavior {
        self.behavior
    }

    /// Updates the hit-test behavior.
    pub fn set_behavior(&mut self, behavior: HitTestBehavior) -> bool {
        if self.behavior == behavior {
            return false;
        }
        self.behavior = behavior;
        true
    }
}

impl std::fmt::Debug for RenderMouseRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderMouseRegion")
            .field("has_mouse_target", &self.mouse_target.is_some())
            .field("cursor", &self.cursor)
            .field("valid_for_mouse_tracker", &self.valid_for_mouse_tracker)
            .field("opaque", &self.opaque)
            .field("behavior", &self.behavior)
            .field("has_child", &self.has_child)
            .finish()
    }
}

impl flui_foundation::inspect::Inspect for RenderMouseRegion {
    fn kind(&self) -> &'static str {
        "RenderMouseRegion"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.value(
            "cursor",
            match &self.cursor {
                CursorRequest::Defer => Value::Variant {
                    ty: "CursorRequest",
                    name: "Defer",
                },
                CursorRequest::Show(Cursor::Icon(icon)) => Value::Variant {
                    ty: "CursorIcon",
                    name: icon.name(),
                },
                CursorRequest::Show(Cursor::Image(_)) => Value::Variant {
                    ty: "Cursor",
                    name: "Image",
                },
                CursorRequest::Show(Cursor::Hidden) => Value::Variant {
                    ty: "Cursor",
                    name: "Hidden",
                },
            },
        )
        .default_value(Value::Variant {
            ty: "CursorRequest",
            name: "Defer",
        });
        out.field("has_mouse_target", &self.mouse_target.is_some())
            .default(&false);
        out.field("valid_for_mouse_tracker", &self.valid_for_mouse_tracker);
        out.field("opaque", &self.opaque);
        out.field("behavior", &self.behavior);
    }
}

impl RenderBox for RenderMouseRegion {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        if ctx.child_count() > 0 {
            self.has_child = true;
            let child_size = ctx.layout_child(0, constraints)?;
            ctx.position_child(0, Offset::ZERO);
            Ok(child_size)
        } else {
            self.has_child = false;
            Ok(constraints.biggest())
        }
    }

    flui_rendering::forward_single_child_intrinsics!();
    flui_rendering::forward_single_child_baselines!();

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        if ctx.child_count() > 0 {
            ctx.child_dry_layout(0, constraints)
        } else {
            Ok(constraints.biggest())
        }
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }

        let child_hit = self.has_child && ctx.hit_test_child_at_offset(0, Offset::ZERO);
        let hit_target = match self.behavior {
            HitTestBehavior::Opaque => true,
            HitTestBehavior::DeferToChild | HitTestBehavior::Translucent => child_hit,
        };

        if hit_target || self.behavior == HitTestBehavior::Translucent {
            ctx.register_self_hit_entry();
        }

        hit_target && self.opaque
    }

    fn mouse_cursor(&self) -> CursorRequest {
        self.cursor.clone()
    }

    fn mouse_tracker_annotation(
        &self,
        id: flui_foundation::RenderId,
    ) -> Option<MouseTrackerAnnotation> {
        self.valid_for_mouse_tracker
            .then(|| self.mouse_target.clone())
            .flatten()
            .map(|target| MouseTrackerAnnotation::new(id, target))
    }
}

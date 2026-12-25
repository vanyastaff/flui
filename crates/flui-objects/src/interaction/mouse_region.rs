//! `RenderMouseRegion`: an area that tracks the mouse over it and asks for a cursor.

use flui_foundation::inspect::{Fields, Inspect, Value};
use flui_interaction::events::Cursor;
use flui_interaction::pointer::{CursorRequest, HitTestBehavior, MouseRegionTarget};
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Targets, Through};

/// Puts a mouse region and a cursor on its entry of a hit path. The layout and the paint are the
/// child's; without a child it takes all the room it is given.
///
/// ```
/// use flui_interaction::events::CursorIcon;
/// use flui_interaction::pointer::CursorRequest;
/// use flui_objects::RenderMouseRegion;
///
/// let link = RenderMouseRegion::new()
///     .with_cursor(CursorRequest::Show(CursorIcon::Pointer.into()));
/// assert!(link.target().is_none());
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderMouseRegion {
    #[affects(none)]
    target: Option<MouseRegionTarget>,
    #[affects(none)]
    cursor: CursorRequest,
    #[affects(none)]
    opaque: bool,
    #[affects(none)]
    behavior: HitTestBehavior,
}

impl Default for RenderMouseRegion {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderMouseRegion {
    /// An opaque region of the whole box that tracks nothing yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            target: None,
            cursor: CursorRequest::Defer,
            opaque: true,
            behavior: HitTestBehavior::Opaque,
        }
    }

    /// The same, whose enter, hover and exit handlers are those of `target`.
    #[must_use]
    pub fn with_target(mut self, target: Option<MouseRegionTarget>) -> Self {
        self.target = target;
        self
    }

    /// The same, with `cursor` over it.
    #[must_use]
    pub fn with_cursor(mut self, cursor: CursorRequest) -> Self {
        self.cursor = cursor;
        self
    }

    /// The same; one that is not `opaque` hides nothing below it from the pointer.
    #[must_use]
    pub const fn with_opaque(mut self, opaque: bool) -> Self {
        self.opaque = opaque;
        self
    }

    /// The same, hit as `behavior` says where its child is not.
    #[must_use]
    pub const fn with_behavior(mut self, behavior: HitTestBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Whose handlers the mouse runs.
    #[must_use]
    pub const fn target(&self) -> Option<&MouseRegionTarget> {
        self.target.as_ref()
    }

    /// The cursor over it.
    #[must_use]
    pub const fn cursor(&self) -> &CursorRequest {
        &self.cursor
    }
}

impl Render for RenderMouseRegion {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .fills_without_child()
        .hit(|region| {
            let hit = Hit::behind_child(region.behavior);
            if region.opaque {
                hit
            } else {
                hit.letting_through()
            }
        })
        .targets(|region| {
            Targets::NONE
                .with_mouse(region.target.clone())
                .with_cursor(region.cursor.clone())
        });
}

impl Inspect for RenderMouseRegion {
    fn kind(&self) -> &'static str {
        "RenderMouseRegion"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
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
        out.field("has_mouse_target", &self.target.is_some())
            .default(&false);
        out.field("opaque", &self.opaque);
        out.field("behavior", &self.behavior);
    }
}

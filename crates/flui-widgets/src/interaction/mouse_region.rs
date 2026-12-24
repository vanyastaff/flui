//! [`MouseRegion`] — hover/cursor interaction widget.

use std::rc::Rc;

use crate::widget_state::WidgetStatesController;
use flui_foundation::CreationSite;
use flui_foundation::geometry::Offset;
use flui_interaction::{
    events::Cursor,
    pointer::{
        CursorRequest, HitTestBehavior, MouseEnterCallback, MouseExitCallback, MouseHoverCallback,
        MouseRegionCallbacks,
    },
};
use flui_objects::RenderMouseRegion;
use flui_platform::input::pointer::PointerSource;
use flui_rendering::protocol::BoxProtocol;
use flui_view::handler::Handler;
use flui_view::{
    Child, EventContext, EventOutcome, IntoView, RenderView, WriterSource, impl_render_view,
};

/// An enter, hover or exit callback, stored already adapted to report its
/// outcome.
type MouseCallback = Rc<dyn Fn(&mut EventContext<'_>, PointerSource, Offset)>;

/// Store a mouse callback, adapted to report its outcome.
#[track_caller]
fn mouse_callback<F, R>(callback: F) -> MouseCallback
where
    F: Fn(&mut EventContext<'_>, PointerSource, Offset) -> R + 'static,
    R: EventOutcome,
{
    let handler = Handler::new(callback);
    Rc::new(move |ctx: &mut EventContext<'_>, pointer, position| {
        handler.enter(ctx)(ctx, pointer, position).report();
    })
}

/// Wrap a stored callback into the lane's shape: one write per event.
fn in_write(writer: &WriterSource, callback: &MouseCallback) -> Rc<dyn Fn(PointerSource, Offset)> {
    let writer = writer.clone();
    let callback = Rc::clone(callback);
    Rc::new(move |pointer, position| writer.write(|ctx| callback(ctx, pointer, position)))
}

/// Calls callbacks when the mouse enters, hovers within, or exits its bounds.
///
/// The widget over `RenderMouseRegion`. Layout and paint are pass-through when a child exists;
/// without a child the region grows to the incoming biggest constraint.
///
/// Each callback receives the dispatch's `&mut EventContext<'_>` first, so it
/// writes a signal directly (ADR-0086):
/// `.on_enter(move |ctx, _pointer, _position| hovered.set(ctx, true))`. The
/// pointer metadata preserves kind, role and the optional hardware device identity.
/// region has no `init_state`; it takes the owner's [`WriterSource`] from the
/// render-object context that registers its callbacks. A stationary device's
/// re-hit-test after layout also delivers enter and exit, so those writes
/// land between layout and the next frame's build, which the guard accepts.
#[derive(Clone)]
pub struct MouseRegion {
    on_enter: Option<MouseCallback>,
    on_hover: Option<MouseCallback>,
    on_exit: Option<MouseCallback>,
    cursor: CursorRequest,
    opaque: bool,
    behavior: HitTestBehavior,
    child: Child,
    site: CreationSite,
}

impl Default for MouseRegion {
    #[track_caller]
    fn default() -> Self {
        Self {
            on_enter: None,
            on_hover: None,
            on_exit: None,
            cursor: CursorRequest::Defer,
            opaque: true,
            behavior: HitTestBehavior::Opaque,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for MouseRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MouseRegion")
            .field("on_enter", &self.on_enter.is_some())
            .field("on_hover", &self.on_hover.is_some())
            .field("on_exit", &self.on_exit.is_some())
            .field("cursor", &self.cursor)
            .field("opaque", &self.opaque)
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl MouseRegion {
    /// Creates an opaque mouse region with no callbacks and a deferring cursor.
    #[track_caller]
    pub fn new() -> Self {
        Self::default()
    }

    /// Called when the mouse enters this region.
    #[must_use]
    #[track_caller]
    pub fn on_enter<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerSource, Offset) -> R + 'static,
        R: EventOutcome,
    {
        self.on_enter = Some(mouse_callback(callback));
        self
    }

    /// Called when the mouse moves within this region.
    #[must_use]
    #[track_caller]
    pub fn on_hover<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerSource, Offset) -> R + 'static,
        R: EventOutcome,
    {
        self.on_hover = Some(mouse_callback(callback));
        self
    }

    /// Called when the mouse exits this region.
    #[must_use]
    #[track_caller]
    pub fn on_exit<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerSource, Offset) -> R + 'static,
        R: EventOutcome,
    {
        self.on_exit = Some(mouse_callback(callback));
        self
    }

    /// Sets the cursor the window shows while the pointer is over this region:
    /// a [`CursorIcon`](flui_interaction::events::CursorIcon), an application's
    /// [`CursorImage`](flui_interaction::events::CursorImage) as [`Cursor::Image`], or
    /// [`Cursor::Hidden`] for none. A window that refuses the image (it shows none, by `WindowCapabilities::cursor_image`,
    /// or its window system failed to make the cursor) shows the arrow over
    /// the region; a window with no pointer cursor at all (a phone's) shows
    /// nothing either way.
    #[must_use]
    pub fn cursor(mut self, cursor: impl Into<Cursor>) -> Self {
        self.cursor = CursorRequest::Show(cursor.into());
        self
    }

    /// The cursor as the window is asked for it, `Defer` included: what a
    /// control that resolves its cursor itself hands on.
    #[must_use]
    pub(crate) fn cursor_request(mut self, cursor: CursorRequest) -> Self {
        self.cursor = cursor;
        self
    }

    /// Sets whether the region should block mouse regions visually behind it.
    #[must_use]
    pub fn opaque(mut self, opaque: bool) -> Self {
        self.opaque = opaque;
        self
    }

    /// Sets hit-test behavior. Defaults to [`HitTestBehavior::Opaque`].
    #[must_use]
    pub fn behavior(mut self, behavior: HitTestBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Sets the child whose hover bounds are observed.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// The region a control tracks the pointer with: `states` counts the
    /// pointers inside and holds [`Hovered`](crate::WidgetState::Hovered) from the first in
    /// to the last out (a mouse and a hovering pen are two). It asks for no
    /// cursor.
    #[track_caller]
    pub(crate) fn hovering(states: &WidgetStatesController) -> Self {
        let (entered, left) = (states.clone(), states.clone());
        Self::new()
            .on_enter(move |_ctx: &mut EventContext<'_>, _pointer, _position| {
                entered.pointer_entered();
            })
            .on_exit(move |_ctx: &mut EventContext<'_>, _pointer, _position| left.pointer_left())
    }

    fn configure(&self, render_object: &mut RenderMouseRegion) {
        render_object.set_cursor(self.cursor.clone());
        render_object.set_opaque(self.opaque);
        render_object.set_behavior(self.behavior);
    }

    /// The lane's callback set, each opening its write from `writer`.
    fn mouse_callbacks(&self, writer: &WriterSource) -> MouseRegionCallbacks {
        let on_enter: Option<MouseEnterCallback> = self
            .on_enter
            .as_ref()
            .map(|callback| in_write(writer, callback));
        let on_exit: Option<MouseExitCallback> = self
            .on_exit
            .as_ref()
            .map(|callback| in_write(writer, callback));
        let on_hover: Option<MouseHoverCallback> = self
            .on_hover
            .as_ref()
            .map(|callback| in_write(writer, callback));
        MouseRegionCallbacks {
            on_enter,
            on_exit,
            on_hover,
        }
    }

    fn has_callbacks(&self) -> bool {
        self.on_enter.is_some() || self.on_hover.is_some() || self.on_exit.is_some()
    }

    /// The render object of this region, and whether the lane holds its
    /// callbacks (see [`update_part`](Self::update_part)).
    pub(crate) fn create_part(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
    ) -> (RenderMouseRegion, bool) {
        let mut render_object = RenderMouseRegion::new();
        self.configure(&mut render_object);
        let installed = self.sync_mouse_region_target(ctx, &mut render_object);
        (render_object, installed)
    }

    /// Bring `render_object` to this region, and answer whether the lane now
    /// holds this region's callbacks. `false` when the context has no owner
    /// graph, the lane refused the registration or the replacement, or the
    /// region has no callbacks and never registered: a caller that skips an
    /// unchanged update calls this again until it answers `true`.
    pub(crate) fn update_part(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut RenderMouseRegion,
    ) -> bool {
        self.configure(render_object);
        self.sync_mouse_region_target(ctx, render_object)
    }

    /// Keep the render object's one mouse-region target in sync with the
    /// complete enter/hover/exit callback set, and answer whether the lane
    /// holds this set now.
    ///
    /// A target, once registered, stays registered for as long as the render
    /// object stays mounted — including across a rebuild that empties the
    /// callback set down to none. A `RenderMouseRegion` stays a valid mouse
    /// tracker annotation with empty callback fields for as long as it is
    /// attached; there is no "unregister while still attached" state.
    /// Dropping the lane registration here instead would make
    /// `RenderMouseRegion::mouse_tracker_annotation`
    /// (`crates/flui-objects/src/interaction/mouse_region.rs`) stop
    /// contributing an annotation to hit-test results the moment callbacks
    /// are emptied (it requires `Some(target)`), which a stationary
    /// device's postframe recheck reads as "the region departed" and
    /// resolves a stale exit against the callback set that was active
    /// before the rebuild — see
    /// [`did_unmount_render_object`](Self::did_unmount_render_object) below
    /// for the call that DOES need to end registration, because there the
    /// render object is truly leaving the tree.
    fn sync_mouse_region_target(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut RenderMouseRegion,
    ) -> bool {
        let Some(writer) = ctx.writer_source() else {
            if self.has_callbacks() {
                tracing::debug!(
                    "MouseRegion mounted without an owner graph; \
                     enter/exit events will not be delivered"
                );
            }
            return false;
        };
        match render_object.mouse_region_target() {
            Some(target) => match ctx.replace_mouse_region(target, self.mouse_callbacks(&writer)) {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(?error, "MouseRegion callback replacement failed");
                    false
                }
            },
            None if self.has_callbacks() => {
                match ctx.register_mouse_region(self.mouse_callbacks(&writer)) {
                    Ok(target) => {
                        render_object.set_mouse_region_target(Some(target));
                        true
                    }
                    Err(error) => {
                        tracing::debug!(
                            ?error,
                            "MouseRegion mounted without an active interaction lane; \
                             enter/exit events will not be delivered"
                        );
                        false
                    }
                }
            }
            None => false,
        }
    }
}

/// Detach the target of a mouse region that leaves the tree for good, as
/// its own unmount does: a pending exit is not delivered to it.
pub(crate) fn release_part(
    ctx: &flui_view::RenderObjectContext<'_>,
    render_object: &mut RenderMouseRegion,
) {
    if let Some(target) = render_object.mouse_region_target() {
        // `detach_mouse_region`, not `unregister_mouse_region`: this
        // render object is being permanently removed from the tree, so
        // any pending exit a stationary device's postframe recheck might
        // otherwise resolve against it must not fire. See
        // `RenderObjectContext::detach_mouse_region`'s doc for why the
        // two calls differ.
        if let Err(error) = ctx.detach_mouse_region(target) {
            tracing::debug!(?error, "MouseRegion target detach failed");
        }
        render_object.set_mouse_region_target(None);
    }
}

impl RenderView for MouseRegion {
    type Protocol = BoxProtocol;
    type RenderObject = RenderMouseRegion;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Self::RenderObject {
        // Whether the lane took the callbacks is logged where it refused them.
        self.create_part(ctx).0
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let _installed = self.update_part(ctx, render_object);
        flui_rendering::RenderUpdateImpact::NONE
    }

    fn did_unmount_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) {
        release_part(ctx, render_object);
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(MouseRegion, site = site);

//! [`MouseRegion`] — hover/cursor interaction widget.

use std::rc::Rc;

use crate::widget_state::WidgetStatesController;
use flui_foundation::CreationSite;
use flui_foundation::geometry::Offset;
use flui_interaction::{
    events::Cursor,
    pointer::{
        CursorRequest, HitTestBehavior, MouseEnterCallback, MouseExitCallback, MouseHoverCallback,
        MouseRegionCallbacks, MouseRegionTarget,
    },
};
use flui_objects::RenderMouseRegion;
use flui_platform::input::pointer::PointerSource;
use flui_rendering::protocol::BoxProtocol;
use flui_view::handler::Handler;
use flui_view::{
    Child, ConfiguredView, EventContext, EventOutcome, IntoView, WriterSource, impl_render_view,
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
    ///
    /// The [`Offset`] is the mouse's place in the window (the root's space),
    /// not in this region. For the place in the region's own space, a
    /// [`Listener`](super::Listener)'s `on_pointer_hover` hands both, as
    /// [`PointerDispatch`](flui_interaction::pointer::PointerDispatch) `local` and `global`.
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
    ///
    /// The [`Offset`] is the mouse's place in the window (the root's space),
    /// not in this region. For the place in the region's own space, a
    /// [`Listener`](super::Listener)'s `on_pointer_hover` hands both, as
    /// [`PointerDispatch`](flui_interaction::pointer::PointerDispatch) `local` and `global`.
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
    ///
    /// The [`Offset`] is the mouse's place in the window (the root's space),
    /// not in this region. For the place in the region's own space, a
    /// [`Listener`](super::Listener)'s `on_pointer_hover` hands both, as
    /// [`PointerDispatch`](flui_interaction::pointer::PointerDispatch) `local` and `global`.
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

    /// The render object of this region after `shown`, and whether the lane now holds this
    /// region's callbacks. `false` when the context has no owner graph, the lane refused the
    /// registration or the replacement, or the region has no callbacks and never registered: a
    /// caller that skips an unchanged update asks again until it answers `true`.
    ///
    /// A target, once registered, stays for as long as the render object is mounted, through a
    /// rebuild that empties the callbacks too. Released there, it would leave the hit path, and
    /// the check after the frame would read a mouse that has not moved as gone from the region
    /// and run the exit callback of the build before.
    pub(crate) fn part(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        shown: Option<&RenderMouseRegion>,
    ) -> (RenderMouseRegion, bool) {
        let shown = shown.and_then(RenderMouseRegion::target).cloned();
        let (target, installed) = self.sync_target(ctx, shown);
        let part = RenderMouseRegion::new()
            .with_target(target)
            .with_cursor(self.cursor.clone())
            .with_opaque(self.opaque)
            .with_behavior(self.behavior);
        (part, installed)
    }

    fn sync_target(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        shown: Option<MouseRegionTarget>,
    ) -> (Option<MouseRegionTarget>, bool) {
        if shown.is_none() && !self.has_callbacks() {
            return (None, false);
        }
        let Some(writer) = ctx.writer_source() else {
            tracing::debug!(
                "MouseRegion mounted without an owner graph; \
                 enter/exit events will not be delivered"
            );
            return (shown, false);
        };
        let callbacks = self.mouse_callbacks(&writer);
        match shown {
            Some(target) => {
                let replaced = ctx.replace_mouse_region(target.clone(), callbacks);
                if let Err(error) = &replaced {
                    tracing::warn!(?error, "MouseRegion callback replacement failed");
                }
                (Some(target), replaced.is_ok())
            }
            None => match ctx.register_mouse_region(callbacks) {
                Ok(target) => (Some(target), true),
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        "MouseRegion mounted without an active interaction lane; \
                         enter/exit events will not be delivered"
                    );
                    (None, false)
                }
            },
        }
    }
}

/// Detaches the target of a mouse region that leaves the tree for good, as its own unmount does:
/// a pending exit, which the check after the frame would otherwise resolve against it, is not
/// delivered (`RenderObjectContext::detach_mouse_region`).
pub(crate) fn release_part(ctx: &flui_view::RenderObjectContext<'_>, part: &RenderMouseRegion) {
    if let Some(target) = part.target()
        && let Err(error) = ctx.detach_mouse_region(target.clone())
    {
        tracing::debug!(?error, "MouseRegion target detach failed");
    }
}

impl ConfiguredView for MouseRegion {
    type Protocol = BoxProtocol;
    type Render = RenderMouseRegion;

    fn configure(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        shown: Option<&RenderMouseRegion>,
    ) -> RenderMouseRegion {
        // Whether the lane took the callbacks is logged where it refused them.
        self.part(ctx, shown).0
    }

    fn unmounted(&self, ctx: &flui_view::RenderObjectContext<'_>, last: &RenderMouseRegion) {
        release_part(ctx, last);
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(MouseRegion, site = site);

//! RenderView - Views that create RenderObjects.
//!
//! RenderViews are leaf nodes in the View tree that produce RenderObjects.
//! They bridge the View/Element system with the Render tree for layout and
//! painting.

use std::any::TypeId;

use flui_foundation::ElementId;

use crate::InheritedView;
use crate::context::read_inherited;
use crate::reactive::{Reactive, WriterSource};
use crate::tree::ElementTree;

/// Owner-runtime capabilities available while a [`RenderView`] creates or
/// updates its render object.
///
/// The context is intentionally narrow: it carries only the composition
/// capabilities a render-object widget needs to register owner-local
/// interaction callbacks while keeping the render object itself data-only and
/// `Send + Sync`, and the [`WriterSource`] those callbacks open their
/// [`EventContext`](crate::EventContext) from (ADR-0086 §3).
///
/// A `build` cannot reach it: only `create_render_object` and
/// `update_render_object` receive it, so no view has a path to a writer inside
/// its own `build`.
#[derive(Debug, Clone, Copy)]
pub struct RenderObjectContext<'a> {
    interaction_dispatch: Option<&'a flui_interaction::pointer::InteractionDispatchHandle>,
    graph: Option<&'a Reactive>,
    /// The borrowed tree, present only when the context was minted during a
    /// build (not for a view swap pushed outside one), so
    /// [`depend_on`](Self::depend_on) can resolve inherited data.
    tree: Option<&'a ElementTree>,
    /// This element, for the inherited lookup's ancestry and the recorded
    /// dependency.
    element_id: Option<ElementId>,
    /// Whether the presentation collects its semantics tree.
    collects_semantics: bool,
}

/// Errors returned by owner-runtime operations exposed through
/// [`RenderObjectContext`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RenderObjectContextError {
    /// The render object lifecycle call was not attached to an owner runtime
    /// with an interaction lane.
    #[error("render object context has no interaction capability")]
    InteractionUnavailable,
    /// The owner interaction lane rejected the operation.
    #[error(transparent)]
    Interaction(#[from] flui_interaction::pointer::InteractionDispatchError),
}

impl<'a> RenderObjectContext<'a> {
    /// Construct a context from the active owner interaction handle and the
    /// owner's reactive graph.
    pub(crate) const fn new(
        interaction_dispatch: Option<&'a flui_interaction::pointer::InteractionDispatchHandle>,
        graph: Option<&'a Reactive>,
        collects_semantics: bool,
    ) -> Self {
        Self {
            interaction_dispatch,
            graph,
            tree: None,
            element_id: None,
            collects_semantics,
        }
    }

    /// Construct the context a [`RenderBehavior`](crate::element::RenderBehavior)
    /// hands `update_render_object` during a `build_scope` rebuild: the borrowed
    /// tree is available here, so [`depend_on`](Self::depend_on) resolves.
    pub(crate) const fn for_rebuild(
        interaction_dispatch: Option<&'a flui_interaction::pointer::InteractionDispatchHandle>,
        graph: Option<&'a Reactive>,
        tree: &'a ElementTree,
        element_id: ElementId,
        collects_semantics: bool,
    ) -> Self {
        Self {
            interaction_dispatch,
            graph,
            tree: Some(tree),
            element_id: Some(element_id),
            collects_semantics,
        }
    }

    /// A detached context for tests or hand-built render objects that are not
    /// mounted under a FLUI owner runtime.
    #[must_use]
    pub const fn detached() -> Self {
        Self::new(None, None, true)
    }

    /// Whether the presentation this render object belongs to collects its
    /// semantics tree: assistive technology is attached, or an agent or a
    /// test holds the tree. What exists only for a collected tree is
    /// registered while this holds and released when it stops; the
    /// configuration is pushed again to every render view when it changes.
    /// `true` outside a runtime, which says nothing else.
    #[must_use]
    pub const fn collects_semantics(&self) -> bool {
        self.collects_semantics
    }

    /// Read the nearest ancestor [`InheritedView`] of type `I`, registering a
    /// dependency so this render element re-runs `update_render_object` when
    /// that provider notifies a change.
    ///
    /// The read resolves while the element builds in a build pass: in the
    /// `create_render_object` of its first build and in the
    /// `update_render_object` of every later one, whether a view swap or a
    /// dependency notification caused it. It returns `None` when no `I`
    /// ancestor is in scope. The dependencies a build records replace those of
    /// the build before, so a provider this element stopped reading stops
    /// rebuilding it.
    pub fn depend_on<I: InheritedView, R>(&self, f: impl FnOnce(&I) -> R) -> Option<R> {
        self.depend_on_set(crate::view::FieldSet::ALL, None, f)
    }

    /// [`depend_on`](Self::depend_on) at field granularity, as
    /// [`BuildContextExt::depend_on_field`](crate::BuildContextExt::depend_on_field)
    /// is: `f` receives the one field `field` names, and the element updates
    /// only when that field changes.
    pub fn depend_on_field<I: InheritedView, F: 'static, R>(
        &self,
        field: &'static crate::view::FieldOf<I::Data, F>,
        f: impl FnOnce(&F) -> R,
    ) -> Option<R> {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0549 §3: the field is typed by the provider's data, which the signature checks"
        )]
        let fields = field.mask().erase();
        self.depend_on_set(fields, None, |provider: &I| f(field.of(provider.data())))
    }

    /// [`depend_on`](Self::depend_on) for a value made of several fields, as
    /// [`BuildContextExt::depend_on_fields`](crate::BuildContextExt::depend_on_fields)
    /// is: the element depends on the fields `f` asks for through
    /// [`Fields::get`](crate::Fields::get).
    pub fn depend_on_fields<I: InheritedView, R>(
        &self,
        f: impl FnOnce(&crate::view::Fields<'_, I::Data>) -> R,
    ) -> Option<R> {
        let asked = std::cell::Cell::new(crate::view::FieldSet::NONE);
        self.depend_on_set(crate::view::FieldSet::NONE, Some(&asked), |provider: &I| {
            crate::context::read_fields(provider.data(), &asked, f)
        })
    }

    fn depend_on_set<I: InheritedView, R>(
        &self,
        fields: crate::view::FieldSet,
        asked: Option<&std::cell::Cell<crate::view::FieldSet>>,
        f: impl FnOnce(&I) -> R,
    ) -> Option<R> {
        let mut result: Option<R> = None;
        let mut once = Some(f);
        read_inherited(
            self.tree?,
            self.element_id?,
            self.graph?,
            TypeId::of::<I>(),
            fields,
            asked,
            &mut |any| {
                if let (Some(provider), Some(call)) = (any.downcast_ref::<I>(), once.take()) {
                    result = Some(call(provider));
                }
            },
        );
        result
    }

    /// The writer source of the owner the render object is mounted under, for
    /// the event callbacks a render view registers (a `Listener`'s pointer
    /// handlers, a `MouseRegion`'s enter and exit). `None` in a
    /// [`detached`](Self::detached) context.
    ///
    /// A render view has no `init_state`, so this is its counterpart of
    /// [`LifecycleContext::writer_source`](crate::LifecycleContext::writer_source).
    #[must_use]
    pub fn writer_source(&self) -> Option<WriterSource> {
        self.graph.map(|graph| WriterSource::new(graph.clone()))
    }

    fn dispatch_handle(
        &self,
    ) -> Result<&flui_interaction::pointer::InteractionDispatchHandle, RenderObjectContextError>
    {
        self.interaction_dispatch
            .ok_or(RenderObjectContextError::InteractionUnavailable)
    }

    /// Register an ordinary pointer handler in the active owner lane.
    ///
    /// The returned target is data-only and may be stored in a render object;
    /// the executable handler remains in the owner-local interaction lane.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_pointer(
        &self,
        handler: impl Fn(flui_interaction::pointer::PointerDispatch<'_>) + 'static,
    ) -> Result<flui_interaction::pointer::PointerTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_pointer(handler)?)
    }

    /// Replace an existing pointer target's handler without changing its
    /// data-plane identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_pointer(
        &self,
        target: flui_interaction::pointer::PointerTarget,
        handler: impl Fn(flui_interaction::pointer::PointerDispatch<'_>) + 'static,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.replace_pointer(target, handler)?)
    }

    /// Remove a pointer target from future route resolution.
    ///
    /// Existing cached routes retain their strong owner-local cells until they
    /// are released by the dispatch owner.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_pointer(
        &self,
        target: flui_interaction::pointer::PointerTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_pointer(target)?)
    }

    /// Register an arbitrated scroll-signal handler in the active owner lane.
    ///
    /// Unlike an ordinary pointer handler (which only observes), a scroll
    /// handler *competes* for the tick: leaf-first dispatch stops at the first
    /// handler returning `EventPropagation::Stop`. The returned target is data-only
    /// and may be stored in a render object.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_scroll(
        &self,
        handler: impl Fn(
            &flui_platform::input::pointer::ScrollEvent,
        ) -> flui_interaction::pointer::EventPropagation
        + 'static,
    ) -> Result<flui_interaction::pointer::ScrollTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_scroll(handler)?)
    }

    /// Replace an existing scroll target's handler without changing its
    /// data-plane identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_scroll(
        &self,
        target: flui_interaction::pointer::ScrollTarget,
        handler: impl Fn(
            &flui_platform::input::pointer::ScrollEvent,
        ) -> flui_interaction::pointer::EventPropagation
        + 'static,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.replace_scroll(target, handler)?)
    }

    /// Remove a scroll target from future arbitration.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_scroll(
        &self,
        target: flui_interaction::pointer::ScrollTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_scroll(target)?)
    }

    /// Declare that `target` feeds a drag-family recognizer, so a touchpad pan
    /// delivers its contact to it (ADR-0251). See
    /// [`InteractionDispatchHandle::declare_scroll_contact_feed`](flui_interaction::pointer::InteractionDispatchHandle::declare_scroll_contact_feed).
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn declare_scroll_contact_feed(
        &self,
        target: flui_interaction::pointer::PointerTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .declare_scroll_contact_feed(target)?)
    }

    /// Take back [`declare_scroll_contact_feed`](Self::declare_scroll_contact_feed).
    ///
    /// # Errors
    ///
    /// As [`declare_scroll_contact_feed`](Self::declare_scroll_contact_feed).
    pub fn withdraw_scroll_contact_feed(
        &self,
        target: flui_interaction::pointer::PointerTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .withdraw_scroll_contact_feed(target)?)
    }

    /// Register a pointer handler that also answers whether its target would
    /// contend for a press a [`PressProbe`](flui_interaction::pointer::PressProbe)
    /// asks about (a listener's recognizers, a text link's span); the returned
    /// target is data-only, as [`Self::register_pointer`]'s.
    ///
    /// # Errors
    ///
    /// As [`Self::register_pointer`].
    pub fn register_pointer_handler(
        &self,
        handler: impl flui_interaction::pointer::PointerTargetHandler,
    ) -> Result<flui_interaction::pointer::PointerTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_pointer_handler(handler)?)
    }

    /// Replace a target's handler with one that also answers a press probe,
    /// without changing its data-plane identity.
    ///
    /// # Errors
    ///
    /// As [`Self::replace_pointer`].
    pub fn replace_pointer_handler(
        &self,
        target: flui_interaction::pointer::PointerTarget,
        handler: impl flui_interaction::pointer::PointerTargetHandler,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .replace_pointer_handler(target, handler)?)
    }

    /// The probe that asks the pointer targets of this render object's UI
    /// runtime whether they would take a press; `None` in a context mounted
    /// without an interaction lane.
    #[must_use]
    pub fn press_probe(&self) -> Option<flui_interaction::pointer::PressProbe> {
        self.interaction_dispatch
            .map(flui_interaction::pointer::InteractionDispatchHandle::press_probe)
    }

    /// Declare the axis a scroll target scrolls along and whether it has
    /// anywhere to go, so it competes for a touchpad pan (ADR-0251). See
    /// [`InteractionDispatchHandle::declare_scroll_target_axis`](flui_interaction::pointer::InteractionDispatchHandle::declare_scroll_target_axis).
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn declare_scroll_target_axis(
        &self,
        target: flui_interaction::pointer::ScrollTarget,
        axis: flui_foundation::geometry::Axis,
        can_scroll: impl Fn() -> bool + 'static,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .declare_scroll_target_axis(target, axis, can_scroll)?)
    }

    /// Take back [`declare_scroll_target_axis`](Self::declare_scroll_target_axis).
    ///
    /// # Errors
    ///
    /// As [`declare_scroll_target_axis`](Self::declare_scroll_target_axis).
    pub fn withdraw_scroll_target_axis(
        &self,
        target: flui_interaction::pointer::ScrollTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .withdraw_scroll_target_axis(target)?)
    }

    /// Register an arbitrated trackpad pan-zoom handler in the active owner
    /// lane.
    ///
    /// The pan-zoom counterpart of [`register_scroll`](Self::register_scroll):
    /// the handler *competes* for the tick, leaf-first dispatch stopping at
    /// the first one returning `EventPropagation::Stop`, so nested pinch
    /// consumers do not all act on the same gesture. The returned target is
    /// data-only and may be stored in a render object.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_pan_zoom(
        &self,
        handler: impl Fn(
            flui_interaction::pointer::PanZoomDispatch<'_>,
        ) -> flui_interaction::pointer::EventPropagation
        + 'static,
    ) -> Result<flui_interaction::pointer::PanZoomTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_pan_zoom(handler)?)
    }

    /// Replace an existing pan-zoom target's handler without changing its
    /// data-plane identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_pan_zoom(
        &self,
        target: flui_interaction::pointer::PanZoomTarget,
        handler: impl Fn(
            flui_interaction::pointer::PanZoomDispatch<'_>,
        ) -> flui_interaction::pointer::EventPropagation
        + 'static,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.replace_pan_zoom(target, handler)?)
    }

    /// Remove a pan-zoom target from future arbitration.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_pan_zoom(
        &self,
        target: flui_interaction::pointer::PanZoomTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_pan_zoom(target)?)
    }

    /// Register a smart zoom claim handler in the active owner lane.
    ///
    /// The first smart zoom target on the hit path, leaf first, whose handler
    /// returns `Stop` takes the event, so nested zoomable content answers
    /// before its container. The returned target is data-only and may be
    /// stored in a render object.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_smart_zoom(
        &self,
        handler: impl Fn(
            flui_interaction::pointer::SmartZoomDispatch,
        ) -> flui_interaction::pointer::EventPropagation
        + 'static,
    ) -> Result<flui_interaction::pointer::SmartZoomTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_smart_zoom(handler)?)
    }

    /// Replace an existing smart zoom target's handler without changing its
    /// data-plane identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_smart_zoom(
        &self,
        target: flui_interaction::pointer::SmartZoomTarget,
        handler: impl Fn(
            flui_interaction::pointer::SmartZoomDispatch,
        ) -> flui_interaction::pointer::EventPropagation
        + 'static,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .replace_smart_zoom(target, handler)?)
    }

    /// Remove a smart zoom target from future arbitration.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_smart_zoom(
        &self,
        target: flui_interaction::pointer::SmartZoomTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_smart_zoom(target)?)
    }

    /// Register mouse-region callbacks in the active owner lane.
    ///
    /// The returned target is data-only and may be stored in a render object;
    /// enter/exit/hover callbacks remain in the owner-local interaction lane.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_mouse_region(
        &self,
        callbacks: flui_interaction::pointer::MouseRegionCallbacks,
    ) -> Result<flui_interaction::pointer::MouseRegionTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_mouse_region(callbacks)?)
    }

    /// Replace an existing mouse-region target's callbacks without changing
    /// its data-plane identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_mouse_region(
        &self,
        target: flui_interaction::pointer::MouseRegionTarget,
        callbacks: flui_interaction::pointer::MouseRegionCallbacks,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .replace_mouse_region(target, callbacks)?)
    }

    /// Remove a mouse-region target from future annotation resolution,
    /// without invalidating its shared cell's current contents.
    ///
    /// A still-mounted region rebuilt with an empty callback set does NOT
    /// call this — `MouseRegion`'s widget-level sync
    /// (`crates/flui-widgets/src/interaction/mouse_region.rs`) keeps
    /// the target registered and calls
    /// [`replace_mouse_region`](Self::replace_mouse_region) with the empty
    /// set instead, so the region stays a valid annotation with empty
    /// callbacks until it is detached. This method is the lower-level lane
    /// primitive underneath it: existing tracker state may still retain a
    /// strong owner-local cell clone long enough to emit a matching exit
    /// callback for an annotation that was already resolved before this
    /// call. Use [`detach_mouse_region`](Self::detach_mouse_region) instead
    /// when the region's render object is being permanently removed from
    /// the tree (unmounted) — there, the softer contract this method keeps
    /// would let a stationary device's postframe recheck fire a spurious
    /// exit for a region that no longer exists.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_mouse_region(
        &self,
        target: flui_interaction::pointer::MouseRegionTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_mouse_region(target)?)
    }

    /// Remove a mouse-region target AND immediately invalidate its
    /// callbacks, for a region whose render object is being permanently
    /// detached (unmounted). Call this from
    /// [`RenderView::did_unmount_render_object`]
    /// rather than [`unregister_mouse_region`](Self::unregister_mouse_region)
    /// — that method's softer contract (a pending exit may still fire
    /// against a just-unregistered target) is for a lower-level lane caller,
    /// not for this widget-lifecycle case, and would let a stationary
    /// device's postframe recheck fire a spurious exit for a region that no
    /// longer exists.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn detach_mouse_region(
        &self,
        target: flui_interaction::pointer::MouseRegionTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.detach_mouse_region(target)?)
    }

    /// Register a path clipper in the active owner lane.
    ///
    /// The returned target is data-only and may be stored in a render object;
    /// the executable `Fn(Size) -> Path` remains owner-local.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_path_clipper(
        &self,
        clipper: impl Fn(flui_foundation::geometry::Size) -> flui_painting::paint::Path + 'static,
    ) -> Result<flui_interaction::pointer::PathClipTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_path_clipper(clipper)?)
    }

    /// Replace an existing path clipper without changing its data-plane
    /// identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_path_clipper(
        &self,
        target: flui_interaction::pointer::PathClipTarget,
        clipper: impl Fn(flui_foundation::geometry::Size) -> flui_painting::paint::Path + 'static,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .replace_path_clipper(target, clipper)?)
    }

    /// Remove a path clipper from future owner-lane resolution.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_path_clipper(
        &self,
        target: flui_interaction::pointer::PathClipTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_path_clipper(target)?)
    }

    /// Register a shader-mask factory in the active owner lane.
    ///
    /// The returned target is data-only and may be stored in a render object;
    /// the executable `Fn(Rect) -> Shader` remains owner-local.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_shader_mask(
        &self,
        factory: impl Fn(flui_foundation::geometry::Rect<f64>) -> flui_painting::paint::Shader + 'static,
    ) -> Result<flui_interaction::pointer::ShaderMaskTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_shader_mask(factory)?)
    }

    /// Replace an existing shader-mask factory without changing its data-plane
    /// identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_shader_mask(
        &self,
        target: flui_interaction::pointer::ShaderMaskTarget,
        factory: impl Fn(flui_foundation::geometry::Rect<f64>) -> flui_painting::paint::Shader + 'static,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .replace_shader_mask(target, factory)?)
    }

    /// Remove a shader-mask factory from future owner-lane resolution.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_shader_mask(
        &self,
        target: flui_interaction::pointer::ShaderMaskTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_shader_mask(target)?)
    }

    /// Register an owner-local payload in the active owner lane.
    ///
    /// For a render view whose executable state does not fit one callback
    /// shape — a drag target's slot, a semantics node's action table. The
    /// returned target is data-only and may be stored in a render object or
    /// published as hit-test metadata; its dispatcher resolves it back with
    /// `flui_interaction::pointer::resolve_local_payload` on the owner thread.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error when no owner lane is active,
    /// the element was mounted detached, or the owner is gone.
    pub fn register_local_payload(
        &self,
        payload: std::rc::Rc<dyn std::any::Any>,
    ) -> Result<flui_interaction::pointer::LocalPayloadTarget, RenderObjectContextError> {
        Ok(self.dispatch_handle()?.register_local_payload(payload)?)
    }

    /// Replace an existing payload without changing its data-plane identity.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target that no longer belongs to the active owner lane.
    pub fn replace_local_payload(
        &self,
        target: flui_interaction::pointer::LocalPayloadTarget,
        payload: std::rc::Rc<dyn std::any::Any>,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self
            .dispatch_handle()?
            .replace_local_payload(target, payload)?)
    }

    /// Remove a payload from future owner-lane resolution.
    ///
    /// # Errors
    ///
    /// Returns the lane's typed dispatch error for wrong/detached owner state
    /// or for a target already removed from the active owner lane.
    pub fn unregister_local_payload(
        &self,
        target: flui_interaction::pointer::LocalPayloadTarget,
    ) -> Result<(), RenderObjectContextError> {
        Ok(self.dispatch_handle()?.unregister_local_payload(target)?)
    }
}

// ============================================================================
// Helper Functions
// ============================================================================

/// The update of a render object of type `R`, as an element runs it.
///
/// `RenderViewState::lend_update` hands it over.
#[doc(hidden)]
pub type RenderUpdate<'a, R> =
    dyn FnMut(&RenderObjectContext<'_>, &mut R) -> flui_rendering::RenderUpdateImpact + 'a;

/// A View that creates a RenderObject for layout and painting.
///
/// RenderViews are the bridge between the declarative View tree and
/// the imperative RenderObject tree. Each RenderView corresponds to
/// a specific RenderObject type.
///
/// # Type Parameters
///
/// * `R` - The RenderObject type this View creates
///
/// # Example
///
/// ```rust
/// use flui_objects::RenderColoredBox;
/// use flui_rendering::RenderUpdateImpact;
/// use flui_rendering::protocol::BoxProtocol;
/// use flui_foundation::geometry::Size;
/// use flui_view::{RenderObjectContext, RenderView};
///
/// #[derive(Clone)]
/// struct ColoredBox {
///     color: [f32; 4],
/// }
///
/// impl RenderView for ColoredBox {
///     type Protocol = BoxProtocol;
///     type RenderObject = RenderColoredBox;
///
///     fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
///         RenderColoredBox::new(self.color, Size::new(40.0, 24.0))
///     }
///
///     fn update_render_object(
///         &self,
///         _ctx: &RenderObjectContext<'_>,
///         render: &mut Self::RenderObject,
///     ) -> RenderUpdateImpact {
///         render.set_color(self.color)
///     }
/// }
/// ```
pub trait RenderView: Clone + 'static + Sized {
    /// The layout protocol this View uses (BoxProtocol or SliverProtocol).
    type Protocol: flui_rendering::protocol::Protocol;

    /// The RenderObject type this View creates.
    /// Must implement RenderObject<Self::Protocol> for RenderTree storage.
    type RenderObject: flui_rendering::traits::RenderObject<Self::Protocol> + 'static;

    /// Create the render object, configured in full.
    ///
    /// The first build of the element calls it, and calls no
    /// [`update_render_object`](Self::update_render_object) after it: what
    /// that hook would set, inherited values read through `ctx` included, is
    /// set here too, or the first frame shows an object that lacks it. An
    /// object the `ParentDataView` above could not place is released
    /// ([`did_unmount_render_object`](Self::did_unmount_render_object)), and
    /// the next build creates another.
    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> Self::RenderObject;

    /// Update the render object to this view's configuration, and return the
    /// work the change needs.
    ///
    /// Every build after the first calls it: the view was replaced, or an
    /// inherited value the last build read changed.
    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact;

    /// Lends this view's update to `apply`, which runs it once on the render object. The
    /// element updates through this method.
    ///
    /// What the update replaces may be held here, on the stack, and dropped once `apply` has
    /// returned: the render object is back in its tree by then and the impact applied.
    #[doc(hidden)]
    fn lend_update(&self, apply: &mut dyn FnMut(&mut RenderUpdate<'_, Self::RenderObject>)) {
        apply(&mut |ctx, render_object| self.update_render_object(ctx, render_object));
    }

    /// Release owner-runtime resources associated with a render object before it
    /// is removed from the render tree.
    ///
    /// Default implementation is a no-op. Interactive render-object widgets use
    /// this hook to unregister owner-local targets while the same owner context
    /// that created/updated them is active.
    fn did_unmount_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) {
    }

    /// Whether this View can have children.
    ///
    /// Override to return true for single/multi child variants.
    fn has_children(&self) -> bool {
        false
    }

    /// Visit child views for mounting.
    ///
    /// Override for single/multi child variants to provide access to children.
    /// The visitor is called once for each child view, handed shared as the
    /// `BoxedView` the view holds, so the reconciler mounts or updates the
    /// child with that very allocation instead of a copy.
    ///
    /// Default implementation does nothing (leaf widgets have no children).
    fn visit_child_views(&self, _visitor: &mut dyn FnMut(&crate::BoxedView)) {
        // Default: no children
    }
}

/// Implement View for a RenderView type.
///
/// This macro creates the View implementation for a RenderView type.
///
/// ```rust,ignore
/// impl RenderView for MyPadding {
///     type RenderObject = RenderPadding;
///     // ...
/// }
/// impl_render_view!(MyPadding);
///
/// // A view with a `CreationSite` field reports it through `View::creation_site`:
/// impl_render_view!(MyPadding, site = site);
/// ```
#[macro_export]
macro_rules! impl_render_view {
    ($ty:ty $(, site = $field:ident)?) => {
        impl $crate::View for $ty {
            $crate::__adopt_element!($crate::element::RenderElement<Self>);

            fn create_element(self: std::rc::Rc<Self>) -> $crate::element::ElementKind {
                $crate::element::ElementKind::render_variable(self)
            }

            fn declared_at(&self) -> $crate::__private::CreationSite {
                $crate::__private::CreationSite::here()
            }

            $(
                fn creation_site(&self) -> $crate::__private::CreationSite {
                    self.$field
                }
            )?
        }
        $crate::__adopter_entry!($ty, $crate::element::RenderElement<$ty>);
    };
}

/// Implements [`RenderView::has_children`] + [`RenderView::visit_child_views`]
/// for the standard single-child widget shape (`child: Option<BoxedView>`), invoked
/// from *inside* the `impl RenderView for …` block:
///
/// ```rust,ignore
/// impl RenderView for MyProxyBox {
///     // ...
///     flui_view::single_child_view_children!();
/// }
/// ```
///
/// Pass a field name when the child is stored under something other than
/// `child`.
#[macro_export]
macro_rules! single_child_view_children {
    () => {
        $crate::single_child_view_children!(child);
    };
    ($field:ident) => {
        fn has_children(&self) -> bool {
            self.$field.is_some()
        }

        fn visit_child_views(&self, visitor: &mut dyn FnMut(&$crate::BoxedView)) {
            if let Some(child) = $crate::__private::OnlyChild::only_child(&self.$field) {
                visitor(&child);
            }
        }
    };
}

// NOTE: RenderElement implementation has been moved to unified Element
// architecture. See crates/flui-view/src/element/typed_element.rs and
// element/behavior.rs The type alias is exported from element/mod.rs:
//   pub type RenderElement<V> = Element<V, Variable, RenderBehavior<V>>;

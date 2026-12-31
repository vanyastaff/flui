//! [`Scaffold`] — the top-level Material page structure: an app bar, a body,
//! a floating action button, and drawer/end-drawer slots, laid out by the
//! private `ScaffoldLayoutDelegate` defined further down in this module.

use std::any::Any;

use flui_sdk::foundation::TextDirection;
use flui_sdk::foundation::{CreationSite, ElementId};
use flui_sdk::geometry::{EdgeInsets, Offset, Size};
use flui_sdk::painting::styling::Color;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::rendering::{MultiChildLayoutContext, MultiChildLayoutDelegate};
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::handler::{ValueCallback, value_callback};
use flui_sdk::view::prelude::*;
use flui_sdk::view::{GlobalKey, RebuildHandle, impl_inherited_view};
use flui_sdk::widgets::{
    ConstrainedBox, CustomMultiChildLayout, Directionality, LayoutId, PreferredSizeView, Semantics,
};

use crate::horizontal_side::HorizontalSide;

use crate::drawer::{
    Drawer, DrawerAlignment, DrawerController, DrawerControllerState, DrawerHandle,
};
use crate::material::Material;
use crate::scaffold_messenger::{ScaffoldMessengerHandle, ScaffoldMessengerScope};
use crate::snack_bar::SnackBarPresenter;

/// The `app_bar` slot id — see [`ScaffoldLayoutDelegate`].
const SLOT_APP_BAR: &str = "app_bar";
/// The `body` slot id — see [`ScaffoldLayoutDelegate`].
const SLOT_BODY: &str = "body";
/// The `floating_action_button` slot id — see [`ScaffoldLayoutDelegate`].
const SLOT_FLOATING_ACTION_BUTTON: &str = "floating_action_button";
/// The `snack_bar` slot id — see [`ScaffoldLayoutDelegate`].
const SLOT_SNACK_BAR: &str = "snack_bar";
/// The `bottom_navigation_bar` slot id — see [`ScaffoldLayoutDelegate`].
const SLOT_BOTTOM_NAV: &str = "bottom_navigation_bar";
/// The `drawer` slot id — see [`ScaffoldLayoutDelegate`].
const SLOT_DRAWER: &str = "drawer";
/// The `end_drawer` slot id — see [`ScaffoldLayoutDelegate`].
const SLOT_END_DRAWER: &str = "end_drawer";

/// Where the app bar is read among the slots: first, though it is declared after the body.
const APP_BAR_RANK: i32 = -1;

/// The margin between a floating action button and the scaffold edge it
/// floats near.
const FLOATING_ACTION_BUTTON_MARGIN: f64 = 16.0;

/// The top-level Material page structure: an app bar, a body, and a floating
/// action button.
///
/// See [`Scaffold`]'s docs for the implemented slot subset, the inset contract
/// `ScaffoldLayoutDelegate` enforces, and the deferred slot list.
///
/// # Examples
///
/// ```rust
/// use flui_material::{AppBar, Scaffold};
/// use flui_sdk::widgets::Text;
///
/// let _page = Scaffold::new()
///     .app_bar(AppBar::new().title(Text::new("FLUI")))
///     .body(Text::new("Hello"));
/// ```
///
/// # Scope
///
/// Implemented slots: `app_bar`, `body`, `floating_action_button`,
/// `snack_bar`, `bottom_navigation_bar`, `drawer`, and `end_drawer` — the
/// remaining slots (`persistentFooter`, `materialBanner`, `bodyScrim`,
/// `bottomSheet`, `statusBar`) are not implemented; a future slot extends
/// `ScaffoldLayoutDelegate`, it does not restructure it. The `snack_bar` slot
/// only ever carries `SnackBarBehavior.fixed` content — see
/// [`SnackBar`](crate::SnackBar)'s docs for the scope that narrowing implies.
/// `resize_to_avoid_bottom_inset` defaults to `true`.
/// `background_color` falls back to `ColorScheme.surface` (there is no
/// `scaffoldBackgroundColor` on [`crate::ThemeData`] yet — `ColorScheme.surface`
/// is the closer M3 analogue in the meantime).
///
/// ## `bottom_navigation_bar` slot: pads itself, like the app bar
///
/// Mirrors the app bar's own contract (see "The inset contract" below): a
/// [`crate::NavigationBar`] wraps its content in a `SafeArea` and consumes
/// `MediaQuery.padding` internally (its own doc: "If this is used in
/// `Scaffold.bottomNavigationBar` ... the safe area padding is also added to
/// the height automatically"). Two separate insets are involved, and
/// Flutter zeroes them at two different slots:
///
/// - **The slot's OWN `padding.top` is zeroed** (Flutter: `_addIfNonNull(...,
///   removeTopPadding: true, ...)` for `_ScaffoldSlot.bottomNavigationBar`,
///   `flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:3160-3168`) — the bar's internal `SafeArea` honors all
///   four sides by default, so a nonzero ambient `padding.top` (e.g. a
///   status-bar inset that has nothing to do with a BOTTOM bar) would
///   otherwise inflate it to `height + padding.top + padding.bottom` instead
///   of Flutter's `height + padding.bottom`.
/// - **The body's `padding.bottom` is zeroed** (Flutter: `removeBottomPadding:
///   widget.bottomNavigationBar != null ...`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:3029-3030`) —
///   the bar already consumes that inset itself; a `SafeArea` nested in the
///   body reading the un-reduced value would double-pad.
///
/// `ScaffoldLayoutDelegate` measures the bar first (full width, loose
/// height) and folds its measured height into `content_bottom` (`max(minInsets.bottom,
/// bottomWidgetsHeight)` — the greater of the keyboard inset or the bar's
/// height wins), so the body shrinks above it and the floating action
/// button's `content_bottom`-relative position (see below) lifts above it
/// for free, with no separate FAB-specific term.
///
/// ## Drawer wiring
///
/// `Scaffold` is a [`StatefulView`] specifically to own the two
/// [`GlobalKey`]s and the [`DrawerHandle`] the drawer/end-drawer
/// [`DrawerController`]s need — see [`Drawer`]'s docs for the
/// `GlobalKey` bridge and why [`DrawerHandle`] is `!Send`. The state tracks
/// each drawer's opened bool (`crate::drawer::DrawerController::on_open_changed`
/// updates it and reschedules this build only when two slots reorder), which drives the dynamic
/// child order (`if end_drawer_opened { drawer, end_drawer } else {
/// end_drawer, drawer }`) — added last, an open end-drawer's scrim/panel
/// must paint on top of, and hit-test before, a closed start-drawer's edge
/// strip — and `on_drawer_changed`/`on_end_drawer_changed`'s relay to the
/// app author.
///
/// ## The inset contract
///
/// This is the part of Flutter most worth reading closely before touching
/// this file — get it wrong and either the app bar double-shifts the body,
/// or a floating action button hides under the keyboard.
///
/// - **The app bar pads itself.** [`crate::AppBar`] wraps its toolbar in a
///   `SafeArea` and consumes `MediaQuery.padding.top` internally (see
///   [`AppBar`](crate::AppBar)'s docs). This widget's own contribution is only a height *cap*:
///   the `app_bar` slot is wrapped in `ConstrainedBox(max_height:
///   preferred_height + padding.top)` (Flutter: `_appBarMaxHeight =
///   AppBar.preferredHeightFor(...) + topPadding`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:3047-3048`).
///   `ScaffoldLayoutDelegate` itself never adds `padding.top` a second
///   time — `content_top` is simply the app bar's *measured* laid-out
///   height (Flutter: `contentTop = extendBodyBehindAppBar ? 0.0 : appBarHeight`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:1040`). Adding the
///   padding again here would double-shift the body.
/// - **The body's `MediaQuery` is reduced, not passed through.** When an app
///   bar is present the body's ambient `padding.top` is zeroed (it already
///   sits below the app bar, which already consumed that inset); when
///   `resize_to_avoid_bottom_inset` is set the body's `view_insets.bottom`
///   is zeroed too (Flutter: `_addIfNonNull(..., removeTopPadding:
///   widget.appBar != null, removeBottomInset: _resizeToAvoidBottomInset)`,
///   `flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:3027-3031`). Skipping this makes a `SafeArea` nested in the body
///   double-pad. `MediaQueryData` has no `MediaQuery.removePadding`
///   equivalent yet (it is a plain pub-field struct), so the reduced copy is
///   built inline rather than through a helper method.
/// - **The body's constraints are loose**, not tight-width: `max = (width,
///   content_bottom - content_top)`, `min = 0` on both axes (Flutter:
///   `_BodyBoxConstraints(maxWidth: ..., maxHeight: bodyMaxHeight)` — a
///   `BoxConstraints` literal leaves `minWidth`/`minHeight` at their `0.0`
///   default). A body smaller than the available area is legal.
/// - **The floating action button is measured loosely**, then positioned
///   from `content_bottom` — never from the scaffold's raw `size.height`.
///   With the keyboard up (`view_insets.bottom > 0`), `content_bottom`
///   already sits above it; positioning from raw height would hide the
///   button under the keyboard. See `ScaffoldLayoutDelegate`'s docs (further
///   down in this module) for the exact formula and its Flutter citation.
///
/// ## Deferred, and named
///
/// `persistentFooterButtons`, `MaterialBanner`, `bottomSheet`,
/// `extendBody`/`extendBodyBehindAppBar`, non-`endFloat`
/// `FloatingActionButtonLocation`s. Also deferred, specific to the drawer
/// slots this update adds: the `AppBar` auto-hamburger (no `AppBar` ↔
/// `Scaffold` coupling exists yet), per-side `enable_open_drag_gesture`
/// (Flutter: separate `drawerEnableOpenDragGesture`/
/// `endDrawerEnableOpenDragGesture` — this crate exposes one flag for
/// both sides), and `drawerDragStartBehavior`/`drawerBarrierDismissible`
/// overrides at the `Scaffold` level (fixed at
/// `DrawerController`'s own defaults — see `crate::drawer`). None of these
/// slots exist in `ScaffoldLayoutDelegate` yet — the seven that do
/// (`app_bar`/`body`/`floating_action_button`/`snack_bar`/`bottom_navigation_bar`/
/// `drawer`/`end_drawer`) are copied verbatim from `_ScaffoldLayout`'s
/// branches for those same slots, so adding a slot later is additive, not a
/// rewrite.
///
/// ## `ScaffoldMessenger` wiring
///
/// `ScaffoldState` belongs to the nearest ancestor
/// [`crate::ScaffoldMessengerScope`] (if any) and, during `init_state`,
/// outside `build`, registers with it when it is the root of the messenger's
/// nested scaffolds: when no ancestor `ScaffoldState` belongs to the same
/// messenger (Flutter's `_isRoot`). Only a registered scaffold shows the
/// messenger's snack bar, so a scaffold nested in another's body shows none.
/// The scope's handle lookup itself is untracked, while Scaffold's
/// MediaQuery lookup establishes an inherited dependency. Reactivating
/// a retained GlobalKey scaffold therefore schedules `did_change_dependencies`,
/// which re-runs `sync_messenger_registration` against its current ancestry.
/// An ordinary same-type messenger rebuild keeps the same handle identity.
/// Registration is keyed by the scaffold's `ElementId` and idempotent; a
/// change of messenger or of root unregisters from the old messenger before
/// registering anew, and `dispose` unregisters unconditionally. `build` reads
/// `crate::ScaffoldMessengerHandle::current_entry` (private) fresh every call and, if
/// `Some`, mounts a `SnackBarPresenter` at `SLOT_SNACK_BAR` — see
/// [`SnackBar`](crate::SnackBar)'s docs for what that presenter renders.
///
/// **The floating action button sits at the reading end.** `build` resolves
/// the end against the ambient `Directionality` (left-to-right without one)
/// into the side the button hugs, and `ScaffoldLayoutDelegate` carries that
/// side: right, clearing the right safe-area inset, left-to-right; left,
/// clearing the left inset, right-to-left. A direction change rebuilds the
/// scaffold with a delegate whose side differs, so `should_relayout` moves
/// the button without remounting the page. Each drawer resolves its own
/// start or end the same way (see [`Drawer`]).
#[derive(Clone, StatefulView)]
pub struct Scaffold {
    body: Option<BoxedView>,
    app_bar: Option<BoxedView>,
    app_bar_preferred_height: f64,
    floating_action_button: Option<BoxedView>,
    bottom_navigation_bar: Option<BoxedView>,
    resize_to_avoid_bottom_inset: bool,
    background_color: Option<Color>,
    drawer: Option<Drawer>,
    end_drawer: Option<Drawer>,
    on_drawer_changed: Option<ValueCallback<bool>>,
    on_end_drawer_changed: Option<ValueCallback<bool>>,
    drawer_scrim_color: Option<Color>,
    drawer_edge_drag_width: Option<f64>,
    enable_open_drag_gesture: bool,
    #[view(site)]
    site: CreationSite,
}

impl Scaffold {
    /// An empty `Scaffold`: no app bar, no body, no floating action button,
    /// no drawer/end-drawer, `resize_to_avoid_bottom_inset: true`,
    /// `enable_open_drag_gesture: true`, and a `background_color` falling
    /// back to `ColorScheme.surface`.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            body: None,
            app_bar: None,
            app_bar_preferred_height: 0.0,
            floating_action_button: None,
            bottom_navigation_bar: None,
            resize_to_avoid_bottom_inset: true,
            background_color: None,
            drawer: None,
            end_drawer: None,
            on_drawer_changed: None,
            on_end_drawer_changed: None,
            drawer_scrim_color: None,
            drawer_edge_drag_width: None,
            enable_open_drag_gesture: true,
            site: CreationSite::here(),
        }
    }

    /// Sets the primary content, positioned below the app bar (if any) and
    /// above the keyboard (when `resize_to_avoid_bottom_inset` is set).
    #[must_use]
    pub fn body(mut self, body: impl IntoView) -> Self {
        self.body = Some(body.into_view().boxed());
        self
    }

    /// Sets the app bar, pinned to the top of the scaffold.
    ///
    /// `app_bar`'s [`preferred_size`](PreferredSizeView::preferred_size) is
    /// resolved once, here, and its height captured — see
    /// [`PreferredSizeView`]'s module docs on why this crate captures the
    /// size at construction rather than re-consulting it later.
    #[must_use]
    pub fn app_bar(mut self, app_bar: impl PreferredSizeView) -> Self {
        self.app_bar_preferred_height = app_bar.preferred_size().height;
        self.app_bar = Some(app_bar.boxed());
        self
    }

    /// Sets the floating action button, positioned at the bottom of the
    /// content area at the reading end of the ambient `Directionality`, clear
    /// of that side's safe-area inset (the "end float" location — the only
    /// one this crate implements).
    #[must_use]
    pub fn floating_action_button(mut self, floating_action_button: impl IntoView) -> Self {
        self.floating_action_button = Some(floating_action_button.into_view().boxed());
        self
    }

    /// Sets the bottom navigation bar (typically a [`crate::NavigationBar`]),
    /// pinned to the bottom of the scaffold. The body shrinks to make room
    /// above it, and the floating action button lifts above it — see the
    /// [`Scaffold`]'s "`bottom_navigation_bar` slot" section.
    #[must_use]
    pub fn bottom_navigation_bar(mut self, bottom_navigation_bar: impl IntoView) -> Self {
        self.bottom_navigation_bar = Some(bottom_navigation_bar.into_view().boxed());
        self
    }

    /// Whether the body's bottom-view-inset (typically the on-screen
    /// keyboard) shrinks the body's available height. Defaults to `true`.
    #[must_use]
    pub fn resize_to_avoid_bottom_inset(mut self, resize_to_avoid_bottom_inset: bool) -> Self {
        self.resize_to_avoid_bottom_inset = resize_to_avoid_bottom_inset;
        self
    }

    /// Overrides the scaffold's background surface color. Defaults to
    /// `ColorScheme.surface`.
    #[must_use]
    pub fn background_color(mut self, color: Color) -> Self {
        self.background_color = Some(color);
        self
    }

    /// Sets the start-side drawer, opened via
    /// [`DrawerHandle::open_drawer`]/edge-swipe from the start edge.
    #[must_use]
    pub fn drawer(mut self, drawer: Drawer) -> Self {
        self.drawer = Some(drawer);
        self
    }

    /// Sets the end-side drawer, opened via
    /// [`DrawerHandle::open_end_drawer`]/edge-swipe from the end edge.
    #[must_use]
    pub fn end_drawer(mut self, end_drawer: Drawer) -> Self {
        self.end_drawer = Some(end_drawer);
        self
    }

    /// Called whenever the start-side drawer opens or closes.
    #[must_use]
    #[track_caller]
    pub fn on_drawer_changed<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, bool) -> R + 'static,
        R: EventOutcome,
    {
        self.on_drawer_changed = Some(value_callback(callback));
        self
    }

    /// Called whenever the end-side drawer opens or closes.
    #[must_use]
    #[track_caller]
    pub fn on_end_drawer_changed<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, bool) -> R + 'static,
        R: EventOutcome,
    {
        self.on_end_drawer_changed = Some(value_callback(callback));
        self
    }

    /// Overrides both drawers' scrim color. Defaults to `Colors.black54`.
    #[must_use]
    pub fn drawer_scrim_color(mut self, color: Color) -> Self {
        self.drawer_scrim_color = Some(color);
        self
    }

    /// Overrides both drawers' closed-state edge-drag detection width.
    #[must_use]
    pub fn drawer_edge_drag_width(mut self, width: f64) -> Self {
        self.drawer_edge_drag_width = Some(width);
        self
    }

    /// Whether either drawer can be opened with an edge-swipe from closed.
    /// Defaults to `true`. Applies to both `drawer` and `end_drawer` — see
    /// [`Scaffold`]'s docs' deferred-and-named note on the per-side split this
    /// crate does not (yet) expose.
    #[must_use]
    pub fn enable_open_drag_gesture(mut self, enabled: bool) -> Self {
        self.enable_open_drag_gesture = enabled;
        self
    }
}

impl Default for Scaffold {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Scaffold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scaffold")
            .field("has_body", &self.body.is_some())
            .field("has_app_bar", &self.app_bar.is_some())
            .field(
                "has_floating_action_button",
                &self.floating_action_button.is_some(),
            )
            .field(
                "has_bottom_navigation_bar",
                &self.bottom_navigation_bar.is_some(),
            )
            .field("has_drawer", &self.drawer.is_some())
            .field("has_end_drawer", &self.end_drawer.is_some())
            .field(
                "resize_to_avoid_bottom_inset",
                &self.resize_to_avoid_bottom_inset,
            )
            .finish_non_exhaustive()
    }
}

/// Publishes a [`DrawerHandle`] to a [`Scaffold`]'s subtree — the runtime
/// capability to open/close its drawer/end-drawer. Narrowed to the drawer
/// runtime API (this crate's `ScaffoldState` has no snack-bar/bottom-sheet
/// API yet).
#[derive(Clone, Debug)]
pub struct ScaffoldScope {
    handle: DrawerHandle,
    /// Which drawers the scaffold of this build has: what the views that imply a button for them
    /// depend on, since the handle reads the present.
    drawers: Drawers,
    child: BoxedView,
    site: CreationSite,
}

impl ScaffoldScope {
    /// Access the nearest ancestor [`Scaffold`]'s [`DrawerHandle`].
    ///
    /// # Panics
    ///
    /// Panics if there is no [`Scaffold`] ancestor. Use
    /// [`maybe_of`](Self::maybe_of) for a non-panicking variant.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> DrawerHandle {
        Self::maybe_of(ctx).expect(
            "ScaffoldScope::of called with no Scaffold ancestor in the tree — wrap the subtree \
             in a Scaffold, or use ScaffoldScope::maybe_of with a caller-chosen fallback",
        )
    }

    /// Look up the nearest ancestor [`Scaffold`]'s [`DrawerHandle`]. Returns
    /// `None` if there is no [`Scaffold`] ancestor.
    ///
    /// No dependency is registered: the handle is a stable capability object
    /// (its own methods read live state), not a value whose *identity*
    /// changing should trigger a rebuild — same reasoning `crate::theme::Theme`'s
    /// sibling lookups document for other stable ambient handles.
    #[must_use]
    pub fn maybe_of(ctx: &dyn BuildContext) -> Option<DrawerHandle> {
        ctx.get::<Self, _>(|scope| scope.handle.clone())
    }

    /// The nearest scaffold's handle and which drawers it has, rebuilding the caller when one
    /// comes or goes.
    pub(crate) fn drawers(ctx: &dyn BuildContext) -> Option<(DrawerHandle, Drawers)> {
        ctx.depend_on::<Self, _>(|scope| (scope.handle.clone(), scope.drawers))
    }
}

/// Which drawers a [`Scaffold`] has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Drawers {
    pub(crate) start: bool,
    pub(crate) end: bool,
}

impl InheritedView for ScaffoldScope {
    type Data = DrawerHandle;

    fn data(&self) -> &Self::Data {
        &self.handle
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        // The handle is the same stable object across every rebuild (created
        // once in `ScaffoldState::create_state`).
        self.drawers != old.drawers
    }
}

impl_inherited_view!(ScaffoldScope, site = site);

/// Persistent state behind [`Scaffold`] — see [`Scaffold`]'s "Drawer
/// wiring" and "`ScaffoldMessenger` wiring" sections.
pub struct ScaffoldState {
    handle: DrawerHandle,
    /// `build_drawer_controller`'s `on_open_changed` closures capture a
    /// clone of this handle: `build()` receives a `BuildContext`, which has
    /// no `rebuild_handle()` — only `LifecycleContext` offers it (ADR-0018).
    rebuild: RebuildHandle,
    /// This scaffold's own `ElementId`, held because `dispose` receives no
    /// context and unregisters from [`Self::messenger`] by it.
    element_id: ElementId,
    /// The nearest ancestor messenger's [`ScaffoldMessengerHandle`] (if any)
    /// — see [`Scaffold`]'s "`ScaffoldMessenger` wiring" section.
    messenger: Option<ScaffoldMessengerHandle>,
    /// Whether this scaffold presents [`Self::messenger`]'s snack bars and is
    /// registered with it: no ancestor scaffold belongs to the same
    /// messenger.
    presents_snack_bars: bool,
}

impl std::fmt::Debug for ScaffoldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScaffoldState")
            .field("drawer_open", &self.handle.is_drawer_open())
            .field("end_drawer_open", &self.handle.is_end_drawer_open())
            .field("has_messenger", &self.messenger.is_some())
            .finish_non_exhaustive()
    }
}

impl StatefulView for Scaffold {
    type State = ScaffoldState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ScaffoldState {
            handle: DrawerHandle::new(),
            rebuild: ctx.rebuild_handle(),
            element_id: ctx.element_id(),
            messenger: None,
            presents_snack_bars: false,
        }
    }
}

impl ViewState<Scaffold> for ScaffoldState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        // The primary, guaranteed-to-run registration point — see this
        // method's own doc comment on `Self::sync_messenger_registration`
        // for why `did_change_dependencies` alone is not enough here.
        self.sync_messenger_registration(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        // Reactivation of a retained scaffold refreshes its tracked inherited
        // dependencies, allowing this lifecycle hook to rehome the registration.
        // The helper is a no-op when the current messenger identity is unchanged.
        self.sync_messenger_registration(ctx);
    }

    fn dispose(&mut self) {
        if let Some(messenger) = self.registered() {
            messenger.unregister_scaffold(self.element_id);
        }
        self.messenger = None;
        self.presents_snack_bars = false;
    }

    fn build(&self, view: &Scaffold, ctx: &dyn BuildContext) -> impl IntoView {
        let media_query = MediaQuery::of(ctx);

        self.handle.set_has_drawer(view.drawer.is_some());
        self.handle.set_has_end_drawer(view.end_drawer.is_some());

        let mut children: Vec<LayoutId> = Vec::new();

        if let Some(body) = &view.body {
            let mut reduced_media_query = media_query.clone();
            if view.app_bar.is_some() {
                reduced_media_query.remove_top_padding();
            }
            if view.bottom_navigation_bar.is_some() {
                // Flutter: `removeBottomPadding: widget.bottomNavigationBar !=
                // null ...` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:3029-3030`) — the nav bar already
                // consumes `padding.bottom` internally (see [`Scaffold`]'s
                // "`bottom_navigation_bar` slot" section), so the body must
                // not also see it.
                reduced_media_query.remove_bottom_padding();
            }
            if view.resize_to_avoid_bottom_inset {
                reduced_media_query.remove_bottom_view_inset();
            }
            children.push(LayoutId::new(
                SLOT_BODY,
                MediaQuery::new(reduced_media_query, body.clone()),
            ));
        }

        if let Some(app_bar) = &view.app_bar {
            let max_height = view.app_bar_preferred_height + media_query.padding().top;
            let cap = BoxConstraints {
                max_height,
                ..BoxConstraints::UNCONSTRAINED
            };
            children.push(LayoutId::new(
                SLOT_APP_BAR,
                // Painted over the body, so declared after it; read before it, as it is shown.
                Semantics::new()
                    .reading_rank(APP_BAR_RANK)
                    .child(ConstrainedBox::new(cap).child(app_bar.clone())),
            ));
        }

        if let Some(floating_action_button) = &view.floating_action_button {
            children.push(LayoutId::new(
                SLOT_FLOATING_ACTION_BUTTON,
                floating_action_button.clone(),
            ));
        }

        if let Some(bottom_navigation_bar) = &view.bottom_navigation_bar {
            // Flutter: `removeTopPadding: true` for `_ScaffoldSlot.bottomNavigationBar`
            // (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:3160-3168`) — see [`Scaffold`]'s "pads itself"
            // section. Only `padding.top` is reduced here; `padding.bottom`
            // passes through unreduced so the bar's own `SafeArea` can
            // consume it (that's the whole point of this slot padding
            // itself).
            let mut reduced_media_query = media_query.clone();
            reduced_media_query.remove_top_padding();
            children.push(LayoutId::new(
                SLOT_BOTTOM_NAV,
                MediaQuery::new(reduced_media_query, bottom_navigation_bar.clone()),
            ));
        }

        if let Some((snack_bar, animation, hover)) = self
            .registered()
            .and_then(ScaffoldMessengerHandle::current_entry)
        {
            children.push(LayoutId::new(
                SLOT_SNACK_BAR,
                SnackBarPresenter::new(snack_bar, animation, hover),
            ));
        }

        let drawer_slot = view.drawer.as_ref().map(|drawer| {
            LayoutId::new(
                SLOT_DRAWER,
                self.build_drawer_controller(
                    DrawerAlignment::Start,
                    drawer,
                    self.handle.drawer_key(),
                    self.handle.is_drawer_open(),
                    view.on_drawer_changed.clone(),
                    view,
                ),
            )
        });
        let end_drawer_slot = view.end_drawer.as_ref().map(|end_drawer| {
            LayoutId::new(
                SLOT_END_DRAWER,
                self.build_drawer_controller(
                    DrawerAlignment::End,
                    end_drawer,
                    self.handle.end_drawer_key(),
                    self.handle.is_end_drawer_open(),
                    view.on_end_drawer_changed.clone(),
                    view,
                ),
            )
        });

        // With the end drawer open, the start drawer is added first so the open
        // end drawer's scrim/panel paint on top of, and hit-test before, the
        // closed start drawer's edge strip; otherwise the reverse.
        if self.handle.is_end_drawer_open() {
            children.extend(drawer_slot);
            children.extend(end_drawer_slot);
        } else {
            children.extend(end_drawer_slot);
            children.extend(drawer_slot);
        }

        // The safe-area padding on every edge, with the bottom edge swapped
        // for the keyboard inset when resizing.
        let min_insets = EdgeInsets::new(
            media_query.padding().top,
            media_query.padding().right,
            if view.resize_to_avoid_bottom_inset {
                media_query.view_insets.bottom
            } else {
                0.0
            },
            media_query.padding().left,
        );

        // The raw safe-area bottom inset (e.g. the home-indicator area on iOS),
        // zeroed only while the keyboard is actually up and being resized
        // around.
        let min_view_padding_bottom =
            if view.resize_to_avoid_bottom_inset && media_query.view_insets.bottom != 0.0 {
                0.0
            } else {
                media_query.view_padding.bottom
            };

        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        let delegate = ScaffoldLayoutDelegate {
            min_insets,
            min_view_padding_bottom,
            floating_action_button_side: HorizontalSide::end(direction),
        };

        let mut surface = Material::new();
        if let Some(color) = view.background_color {
            surface = surface.color(color);
        }
        ScaffoldScope {
            handle: self.handle.clone(),
            drawers: Drawers {
                start: view.drawer.is_some(),
                end: view.end_drawer.is_some(),
            },
            child: surface
                .child(CustomMultiChildLayout::new(delegate, children))
                .boxed(),
            site: CreationSite::here(),
        }
    }
}

impl ScaffoldState {
    /// Builds the [`DrawerController`] for one drawer slot, wiring its
    /// `on_open_changed` to update [`DrawerHandle`]'s tracked opened-bool,
    /// rebuild when the two drawer slots change order, and forward to the
    /// app author's callback.
    fn build_drawer_controller(
        &self,
        alignment: DrawerAlignment,
        drawer: &Drawer,
        key: GlobalKey<DrawerControllerState>,
        is_open: bool,
        on_changed: Option<ValueCallback<bool>>,
        view: &Scaffold,
    ) -> DrawerController {
        let handle = self.handle.clone();
        // Made in `create_state` — see `ScaffoldState::rebuild`.
        let rebuild = self.rebuild.clone();
        let set_opened: fn(&DrawerHandle, bool) = match alignment {
            DrawerAlignment::Start => DrawerHandle::set_drawer_opened,
            DrawerAlignment::End => DrawerHandle::set_end_drawer_opened,
        };
        let can_reorder = alignment == DrawerAlignment::End && view.drawer.is_some();

        let mut controller = DrawerController::new(key, alignment, drawer.clone())
            .panel_width(drawer.configured_width())
            .is_open(is_open)
            .enable_open_drag_gesture(view.enable_open_drag_gesture)
            .on_open_changed(move |ctx, opened| {
                let reorder = can_reorder && handle.is_end_drawer_open() != opened;
                set_opened(&handle, opened);
                if reorder {
                    rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
                }
                if let Some(callback) = &on_changed {
                    callback(ctx, opened);
                }
            });
        if let Some(color) = view.drawer_scrim_color {
            controller = controller.scrim_color(color);
        }
        if let Some(width) = view.drawer_edge_drag_width {
            controller = controller.edge_drag_width(width);
        }
        controller
    }

    /// Belongs to the nearest ancestor [`ScaffoldMessengerScope`]'s messenger
    /// (if any) and registers with it when this scaffold presents its snack
    /// bars: when no ancestor scaffold belongs to the same messenger
    /// (Flutter's `_isRoot`,
    /// `flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:242`).
    /// Unregisters from a messenger it no longer presents for. A no-op when
    /// neither changed — see [`ViewState::init_state`]/[`ViewState::did_change_dependencies`]'s
    /// own doc comments for why this runs from both hooks.
    fn sync_messenger_registration(&mut self, ctx: &dyn BuildContext) {
        let messenger = ScaffoldMessengerScope::maybe_of(ctx);
        let presents = messenger.as_ref().is_some_and(|messenger| {
            let outer = ctx
                .find_state::<ScaffoldState, _>(|outer| outer.messenger.clone())
                .flatten();
            outer.as_ref() != Some(messenger)
        });
        let registered = self.registered().cloned();
        self.messenger = messenger;
        self.presents_snack_bars = presents;
        let registering = self.registered().cloned();
        if registered == registering {
            return;
        }
        if let Some(old) = &registered {
            old.unregister_scaffold(self.element_id);
        }
        if let Some(new) = &registering {
            new.register_scaffold(self.element_id, self.rebuild.clone());
        }
    }

    /// The messenger this scaffold is registered with: its own, when it
    /// presents that messenger's snack bars.
    fn registered(&self) -> Option<&ScaffoldMessengerHandle> {
        self.messenger.as_ref().filter(|_| self.presents_snack_bars)
    }
}

/// The layout algorithm for [`Scaffold`]'s `app_bar` / `body` /
/// `floating_action_button` / `snack_bar` / `bottom_navigation_bar` /
/// `drawer` / `end_drawer` slots.
///
/// Narrowed to the seven slots this crate implements — see [`Scaffold`]'s docs for the full
/// deferred-slot list and the inset contract this delegate enforces.
#[derive(Debug, Clone, PartialEq)]
struct ScaffoldLayoutDelegate {
    /// The safe-area padding on every edge, with the bottom edge swapped for
    /// the keyboard inset when `resize_to_avoid_bottom_inset` is set. See
    /// `Scaffold::build`'s citation of `_ScaffoldLayout`'s `minInsets`.
    min_insets: EdgeInsets,
    /// The raw safe-area bottom inset the floating action button must clear
    /// (e.g. the home-indicator area), zeroed while the keyboard is up and
    /// being resized around. See `Scaffold::build`'s citation of
    /// `_ScaffoldState.build`'s `minViewPadding`.
    min_view_padding_bottom: f64,
    /// The side the floating action button hugs: the reading end, resolved
    /// in `Scaffold::build`. Flutter: `_ScaffoldLayout.textDirection`, which
    /// `FabEndOffsetX` resolves "end" against.
    floating_action_button_side: HorizontalSide,
}

impl MultiChildLayoutDelegate for ScaffoldLayoutDelegate {
    fn perform_layout(
        &self,
        ctx: &mut dyn MultiChildLayoutContext,
        size: Size,
    ) -> flui_sdk::rendering::RenderResult<()> {
        // Tight width, loose height (0..size.height) — the app bar reports
        // its own preferred height within that loose band. Flutter:
        // `fullWidthConstraints = looseConstraints.tighten(width: size.width)`
        // (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:1032`).
        let full_width_loose_height = BoxConstraints::new(size.width, size.width, 0.0, size.height);

        let mut content_top = 0.0;
        if ctx.has_child(SLOT_APP_BAR) {
            let app_bar_size = ctx.layout_child(SLOT_APP_BAR, full_width_loose_height)?;
            // `content_top` is the app bar's MEASURED height — already
            // includes whatever top inset the app bar consumed internally
            // (see [`Scaffold`]'s docs). Adding `min_insets.top` again here
            // would double-shift the body.
            content_top = app_bar_size.height;
            ctx.position_child(SLOT_APP_BAR, Offset::ZERO);
        }

        // Flutter: `bottomNavigationBarHeight = layoutChild(bottomNavigationBar,
        // fullWidthConstraints).height; bottomWidgetsHeight +=
        // bottomNavigationBarHeight; bottomNavigationBarTop = max(0.0, bottom
        // - bottomWidgetsHeight)` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:1046-1051`) — measured and
        // bottom-pinned before `content_bottom` is computed, since
        // `content_bottom` itself depends on this height (below).
        let mut bottom_widgets_height = 0.0;
        if ctx.has_child(SLOT_BOTTOM_NAV) {
            let bottom_nav_size = ctx.layout_child(SLOT_BOTTOM_NAV, full_width_loose_height)?;
            bottom_widgets_height += bottom_nav_size.height;
            let bottom_nav_top = (size.height - bottom_widgets_height).max(0.0);
            ctx.position_child(SLOT_BOTTOM_NAV, Offset::new(0.0, bottom_nav_top));
        }

        // Flutter: `contentBottom = max(0, bottom - max(minInsets.bottom,
        // bottomWidgetsHeight))` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:1085-1089`) — the greater of the keyboard
        // inset or the bottom-anchored widgets' height (here, just the
        // bottom navigation bar — no persistent-footer slot in this
        // support) wins.
        let content_bottom =
            (size.height - self.min_insets.bottom.max(bottom_widgets_height)).max(0.0);

        if ctx.has_child(SLOT_BODY) {
            // Loose constraints, not tight-width — see [`Scaffold`]'s docs.
            let body_max_height = (content_bottom - content_top).max(0.0);
            let body_constraints = BoxConstraints::new(0.0, size.width, 0.0, body_max_height);
            ctx.layout_child(SLOT_BODY, body_constraints)?;
            ctx.position_child(SLOT_BODY, Offset::new(0.0, content_top));
        }

        // Flutter: "Set the size of the SnackBar early if the behavior is
        // fixed so the FAB can be positioned correctly" (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:1137-1141`) — this
        // crate only ever mounts `SnackBarBehavior.fixed` content (see
        // [`SnackBar`]'s docs), so the snack bar is always
        // measured and positioned here, before the FAB. Full-width, loose
        // height — its rendered height varies frame-to-frame while its
        // entrance/exit animation runs (the animating child dirties this
        // render object's own layout, which bubbles up to this delegate
        // exactly like any other child-size change).
        let mut snack_bar_size = Size::ZERO;
        if ctx.has_child(SLOT_SNACK_BAR) {
            snack_bar_size = ctx.layout_child(SLOT_SNACK_BAR, full_width_loose_height)?;
            ctx.position_child(
                SLOT_SNACK_BAR,
                Offset::new(0.0, content_bottom - snack_bar_size.height),
            );
        }

        if ctx.has_child(SLOT_FLOATING_ACTION_BUTTON) {
            // Loose on both axes — the button reports its own intrinsic
            // size, never forced from `size` (Flutter: `layoutChild(...,
            // looseConstraints)`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:1157`).
            let fab_size =
                ctx.layout_child(SLOT_FLOATING_ACTION_BUTTON, BoxConstraints::loose(size))?;

            // `FloatingActionButtonLocation.endFloat` (`FabEndOffsetX` +
            // `FabFloatOffsetY`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/floating_action_button_location.dart:687-695` and
            // `flutter/flutter@3.50.1 packages/flutter/lib/src/material/floating_action_button_location.dart:555-581`): the margin and that side's safe-area inset from the
            // reading end.
            let side = self.floating_action_button_side;
            let from_side = FLOATING_ACTION_BUTTON_MARGIN + side.inset(&self.min_insets);
            let fab_x = match side {
                HorizontalSide::Left => from_side,
                HorizontalSide::Right => size.width - from_side - fab_size.width,
            };

            // `FabFloatOffsetY`: `safeMargin = max(margin,
            // minViewPadding.bottom - bottomContentHeight + margin)`, where
            // `bottomContentHeight = scaffoldSize.height - contentBottom`
            // (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/floating_action_button_location.dart:561-568`). This is NOT a flat `margin` in general — with a
            // nonzero `min_view_padding_bottom` (e.g. a 34px home-indicator
            // area) and no keyboard, `bottomContentHeight` is `0` and
            // `safeMargin` grows past `margin` to keep the button clear of
            // that safe-area edge. It only reduces to the flat `margin` when
            // `min_view_padding_bottom <= bottom_content_height` — the
            // ordinary case once the keyboard (which zeroes
            // `min_view_padding_bottom`, see `Scaffold::build`) is up.
            let bottom_content_height = size.height - content_bottom;
            let safe_margin = (self.min_view_padding_bottom - bottom_content_height
                + FLOATING_ACTION_BUTTON_MARGIN)
                .max(FLOATING_ACTION_BUTTON_MARGIN);
            let mut fab_y = content_bottom - fab_size.height - safe_margin;

            // `FabFloatOffsetY`'s snack-bar branch (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/floating_action_button_location.dart:571-576`): a visible
            // snack bar (any nonzero measured height, including a
            // mid-animation, partially-grown one — see the `snack_bar_size`
            // comment above) pulls the FAB up to sit `kFloatingActionButtonMargin`
            // above it, whenever that's tighter than the plain safe-margin
            // position.
            if snack_bar_size.height > 0.0 {
                fab_y = fab_y.min(
                    content_bottom
                        - snack_bar_size.height
                        - fab_size.height
                        - FLOATING_ACTION_BUTTON_MARGIN,
                );
            }
            ctx.position_child(SLOT_FLOATING_ACTION_BUTTON, Offset::new(fab_x, fab_y));
        }

        // Both drawer slots are laid out tight at the scaffold's full size,
        // pinned to the origin; each `DrawerController` handles its own
        // internal open/closed sizing (an edge strip when closed, the full
        // area when open).
        if ctx.has_child(SLOT_DRAWER) {
            ctx.layout_child(SLOT_DRAWER, BoxConstraints::tight(size))?;
            ctx.position_child(SLOT_DRAWER, Offset::ZERO);
        }
        if ctx.has_child(SLOT_END_DRAWER) {
            ctx.layout_child(SLOT_END_DRAWER, BoxConstraints::tight(size))?;
            ctx.position_child(SLOT_END_DRAWER, Offset::ZERO);
        }
        Ok(())
    }

    fn size(&self, constraints: BoxConstraints) -> Size {
        debug_assert!(
            constraints.has_bounded_width() && constraints.has_bounded_height(),
            "Scaffold requires bounded constraints from its parent — mount it under a \
             sized route/window, not inside an unbounded scrollable or unconstrained box"
        );
        constraints.biggest()
    }

    fn should_relayout(&self, old_delegate: &dyn MultiChildLayoutDelegate) -> bool {
        // Flutter: `oldDelegate.minInsets != minInsets || ...` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/scaffold.dart:1297`) —
        // every field is a layout input (the keyboard showing or hiding, a
        // direction change moving the floating action button), so any
        // difference relays out.
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| self != old)
    }
}

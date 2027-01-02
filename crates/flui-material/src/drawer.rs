//! [`Drawer`] and [`DrawerController`] — a Material Design panel that slides
//! in horizontally from the edge of a [`crate::Scaffold`], plus
//! [`DrawerHandle`] — the runtime capability to open/close it.
//!
//! # Structure
//!
//! `DrawerController` owns a 246ms [`AnimationController`] that
//! drives the open/close/drag/fling state machine; `Drawer` is the
//! M3-styled content panel it wraps.
//!
//! ## The `GlobalKey` bridge (why `DrawerHandle` exists)
//!
//! The `Scaffold` opens a drawer by reaching into its own
//! `DrawerController` child through a
//! `GlobalKey<DrawerControllerState>` its `State` holds.
//! [`DrawerHandle`] wraps the same two
//! `GlobalKey<DrawerControllerState>` instances [`crate::Scaffold`]'s state
//! attaches to the `drawer`/`end_drawer` `DrawerController`s it builds, so
//! `DrawerHandle::open_drawer`/`close_drawer` drive them directly.
//!
//! `DrawerHandle` is deliberately **`Rc`-based and `!Send`**, not
//! `Arc`/`Send + Sync`: `GlobalKey::with_current_state` resolves against the
//! owner-thread element-tree registry, and state only the owner thread touches
//! carries no `Send` (ADR-0323).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use std::time::Duration;

use flui_sdk::animation::Animatable;
use flui_sdk::animation::{Animation, AnimationController, DrivenController, Tween};
use flui_sdk::foundation::panic::FirstPanic;
use flui_sdk::foundation::{CreationSite, TextDirection};
use flui_sdk::geometry::Radius;
use flui_sdk::interaction::GestureEndReason;
use flui_sdk::painting::paint::Clip;
use flui_sdk::painting::styling::{BorderRadius, BorderRadiusExt, Color};
use flui_sdk::rendering::objects::TranslationFraction;
use flui_sdk::rendering::{BoxConstraints, HitTestBehavior};
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::environment::AnimationRegistryScope;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::handler::value_callback;
use flui_sdk::view::prelude::*;
use flui_sdk::view::{GlobalKey, impl_inherited_view};
use flui_sdk::widgets::{
    Align, BlockSemantics, ColoredBox, ConstrainedBox, Directionality, DragSlot, FadeTransition,
    GestureDetector, LayoutBuilder, MessageText, Semantics, SizedBox, SlideTransition, Stack,
    WidgetsMessages,
};

use crate::drawer_focus::DrawerFocus;
use crate::horizontal_side::HorizontalSide;
use crate::material::Material;
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// Default width of a [`Drawer`].
pub(crate) const DEFAULT_DRAWER_WIDTH: f64 = 304.0;
/// Default width of the closed-state edge-drag detection zone — `_kEdgeDragWidth`.
const EDGE_DRAG_WIDTH: f64 = 20.0;
/// Fling-velocity threshold, in normalized (value/second) units —
/// `_kMinFlingVelocity`.
const MIN_FLING_VELOCITY: f64 = 365.0;
/// The drawer's settle-animation duration — `_kBaseSettleDuration`.
const BASE_SETTLE_DURATION: Duration = Duration::from_millis(246);
/// M3 default elevation.
const ELEVATION: f64 = 1.0;
/// M3 default corner radius on the drawer's end-facing edge.
const CORNER_RADIUS: f64 = 16.0;
/// `Colors.black54` (`material/colors.dart`) — the default drawer scrim.
const BLACK54: Color = Color::rgba(0, 0, 0, 0x8A);

/// Which reading edge of the [`crate::Scaffold`] a drawer slides in from.
///
/// The edge resolves against the ambient
/// [`Directionality`]: `Start` is the left
/// side left-to-right and the right side right-to-left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a drawer opens from one of a bar's two edges"
)]
pub enum DrawerAlignment {
    /// The edge the reading direction starts from.
    Start,
    /// The edge the reading direction ends at.
    End,
}

impl DrawerAlignment {
    /// The side of the screen this edge is under `direction`.
    fn side(self, direction: TextDirection) -> HorizontalSide {
        match self {
            Self::Start => HorizontalSide::start(direction),
            Self::End => HorizontalSide::end(direction),
        }
    }
}

/// Publishes the side of the screen the enclosing [`DrawerController`] is
/// flush with to its mounted content, so a [`Drawer`] can round the corners
/// facing the interior. Private: `DrawerController` is the only publisher,
/// `Drawer` the only reader.
#[derive(Clone)]
struct DrawerSideScope {
    side: HorizontalSide,
    child: BoxedView,
}

impl InheritedView for DrawerSideScope {
    type Data = HorizontalSide;

    fn data(&self) -> &Self::Data {
        &self.side
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.side != old.side
    }
}

impl_inherited_view!(DrawerSideScope);

/// The end-rounded [`MaterialShape`] for a drawer flush with `side` — 16dp on
/// the edge facing the scaffold's interior, sharp on the edge flush with the
/// screen.
fn end_rounded_shape(side: HorizontalSide) -> MaterialShape {
    let rounded = Radius::circular(CORNER_RADIUS);
    let square = Radius::ZERO;
    match side {
        // top_left, top_right, bottom_right, bottom_left.
        HorizontalSide::Left => {
            MaterialShape::RoundedRect(BorderRadius::only(square, rounded, rounded, square))
        }
        HorizontalSide::Right => {
            MaterialShape::RoundedRect(BorderRadius::only(rounded, square, square, rounded))
        }
    }
}

/// A Material Design panel that slides in horizontally to show navigation
/// links, set on [`crate::Scaffold::drawer`]/[`crate::Scaffold::end_drawer`].
///
/// M3 styling:
/// [`ColorScheme::surface_container_low`](crate::ColorScheme::surface_container_low)
/// background, elevation `1.0`, a 16dp shape rounded on the corners facing
/// the scaffold's interior, width 304 by
/// default. [`crate::theme_data::ThemeData`] has no `DrawerTheme` extension
/// slot yet — see [`Drawer`]'s docs.
///
/// # Examples
///
/// ```rust
/// use flui_material::Drawer;
/// use flui_sdk::widgets::Text;
///
/// let _drawer = Drawer::new().child(Text::new("Navigation"));
/// ```
///
/// ## Drag extent follows the constrained declared panel width
///
/// `Scaffold` passes `Drawer::configured_width` to the controller. A
/// [`flui_sdk::widgets::LayoutBuilder`] caps that declared width by the actual
/// incoming maximum width, matching the standard `Drawer` under its loose
/// `Align` constraints. Before layout, the configured width remains the fallback.
/// A custom controller child must declare its panel extent with
/// [`DrawerController::panel_width`]; this is not arbitrary descendant measurement.
/// An empty or unusable extent ignores movement and settles by position without
/// dividing velocity by that extent.
///
/// ## The keyboard
///
/// An open drawer has the focus: Tab goes round its controls and not to the page it covers, and
/// Escape, from other than a text field, closes it where a tap on the scrim does. As it closes, the
/// focus goes back to what had it.
///
/// ## Start and end are reading edges
///
/// `DrawerController::build` resolves its [`DrawerAlignment`] against the
/// ambient [`flui_sdk::widgets::Directionality`] (left-to-right without one)
/// into the physical side the drawer is flush with. That side, not the
/// alignment, places the panel and its closed edge strip, picks the safe-area
/// inset the strip widens by, signs drag and fling movement, and tells
/// [`Drawer`] which corners to round. A direction change while the drawer is
/// open or mid-drag moves it to the other side at the same progress: the
/// controller's value is the fraction open, which no side changes.
///
/// ## Deferred, and named
///
/// `DrawerTheme` (no such theme-extension slot exists yet in this crate — see
/// `theme_data.rs`'s scope note), the `AppBar` auto-hamburger, and
/// local-history back-dismissal (`LocalHistoryEntry`: this
/// support has no `ModalRoute`-integrated history-entry mechanism to hang
/// it on). `RepaintBoundary` is also skipped — a paint-layer optimization
/// hint with no observable behavior difference for this crate's tests.
#[derive(Clone, StatelessView)]
pub struct Drawer {
    background_color: Option<Color>,
    elevation: f64,
    shadow_color: Option<Color>,
    width: f64,
    child: Option<BoxedView>,
    #[view(site)]
    site: CreationSite,
}

impl Drawer {
    /// A drawer with M3 defaults and no content.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            background_color: None,
            elevation: ELEVATION,
            shadow_color: None,
            width: DEFAULT_DRAWER_WIDTH,
            child: None,
            site: CreationSite::here(),
        }
    }

    /// Overrides the panel's background color. Defaults to
    /// `ColorScheme.surfaceContainerLow`.
    #[must_use]
    pub fn background_color(mut self, color: Color) -> Self {
        self.background_color = Some(color);
        self
    }

    /// Overrides the panel's elevation. Defaults to `1.0`. A negative or
    /// non-finite elevation casts no shadow (the physical model stores it
    /// as `0.0`).
    #[must_use]
    pub fn elevation(mut self, elevation: f64) -> Self {
        self.elevation = elevation;
        self
    }

    /// Overrides the color of the shadow the elevation casts. Defaults to
    /// transparent: the M3 drawer casts no shadow at any elevation.
    #[must_use]
    pub fn shadow_color(mut self, color: Color) -> Self {
        self.shadow_color = Some(color);
        self
    }

    /// Overrides the panel's width. Defaults to 304 (the M3 drawer width) — see the
    /// [`Drawer`]'s docs on why this value, not a live measurement, is what drives
    /// [`DrawerController`]'s drag math.
    ///
    /// A negative or NaN width is stored as `0.0`, a panel with no extent
    /// that no drag moves. `+∞` is kept: layout bounds the panel by the
    /// width the scaffold offers, and the drag math by the laid-out width.
    #[must_use]
    pub fn width(mut self, width: f64) -> Self {
        self.width = if width > 0.0 { width } else { 0.0 };
        self
    }

    /// Sets the panel's content — typically a `ListView` of navigation items.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Some(child.into_view().boxed());
        self
    }

    /// The configured width — what [`crate::Scaffold`] passes to
    /// [`DrawerController::panel_width`] when it builds the controller
    /// wrapping this drawer.
    #[must_use]
    pub fn configured_width(&self) -> f64 {
        self.width
    }
}

impl Default for Drawer {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Drawer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drawer")
            .field("elevation", &self.elevation)
            .field("width", &self.width)
            .field("has_child", &self.child.is_some())
            .finish_non_exhaustive()
    }
}

impl StatelessView for Drawer {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        // A dependency: the side flips with the ambient direction. Outside a
        // controller the drawer is a start drawer, flush with the reading start.
        let side = ctx
            .depend_on::<DrawerSideScope, _>(|scope| *scope.data())
            .unwrap_or_else(|| {
                HorizontalSide::start(Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr))
            });

        let background_color = self
            .background_color
            .unwrap_or(theme.color_scheme.surface_container_low);

        let mut material = Material::new()
            .color(background_color)
            .elevation(self.elevation)
            .shadow_color(self.shadow_color.unwrap_or(Color::TRANSPARENT))
            .shape(end_rounded_shape(side))
            .clip_behavior(Clip::AntiAlias);
        if let Some(child) = &self.child {
            material = material.child(child.clone());
        }

        ConstrainedBox::new(BoxConstraints::UNCONSTRAINED.tighten(Some(self.width), None))
            .child(material)
    }
}

/// An owned, `Rc`-based (owner-affine, **not** `Send`/`Sync`) capability to
/// open/close a [`crate::Scaffold`]'s drawer/end-drawer from anywhere in its
/// subtree. Published via `ScaffoldScope` (`crate::ScaffoldScope::of`/
/// `maybe_of`). See [`Drawer`]'s docs for why this stays `!Send`.
#[derive(Clone, Debug)]
pub struct DrawerHandle {
    shared: Rc<DrawerHandleShared>,
}

#[derive(Debug)]
struct DrawerHandleShared {
    drawer_key: GlobalKey<DrawerControllerState>,
    end_drawer_key: GlobalKey<DrawerControllerState>,
    drawer: Cell<DrawerSlot>,
    end_drawer: Cell<DrawerSlot>,
}

/// One drawer slot of a [`crate::Scaffold`], as its [`DrawerHandle`] records
/// it: whether the scaffold configures a drawer there and, if it does,
/// whether that drawer last reported itself open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawerSlot {
    /// The scaffold configures no drawer on this side.
    Absent,
    /// A drawer is configured and closed.
    Closed,
    /// A drawer is configured and open.
    Open,
}

impl DrawerSlot {
    /// The slot once the scaffold's build says whether it configures a
    /// drawer here. A drawer that appears starts closed; one that goes takes
    /// its open state with it, so a drawer configured again starts closed.
    fn configured(self, present: bool) -> Self {
        match (self, present) {
            (_, false) => Self::Absent,
            (Self::Absent, true) => Self::Closed,
            (slot @ (Self::Closed | Self::Open), true) => slot,
        }
    }

    /// The slot once its drawer reports `opened`. A report that reaches an
    /// absent slot is dropped: no drawer is configured there to be open.
    fn reported(self, opened: bool) -> Self {
        match self {
            Self::Absent => Self::Absent,
            Self::Closed | Self::Open if opened => Self::Open,
            Self::Closed | Self::Open => Self::Closed,
        }
    }
}

/// Moves `slot` to `next(slot)`.
fn update_slot(slot: &Cell<DrawerSlot>, next: impl FnOnce(DrawerSlot) -> DrawerSlot) {
    slot.set(next(slot.get()));
}

impl DrawerHandle {
    /// A handle to an as-yet-unconfigured scaffold: both slots absent.
    /// [`crate::Scaffold`]'s own state creates one of these once and keeps
    /// it for its whole life.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            shared: Rc::new(DrawerHandleShared {
                drawer_key: GlobalKey::new(),
                end_drawer_key: GlobalKey::new(),
                drawer: Cell::new(DrawerSlot::Absent),
                end_drawer: Cell::new(DrawerSlot::Absent),
            }),
        }
    }

    /// The [`GlobalKey`] `crate::Scaffold` must attach to the `DrawerController`
    /// it builds for `Scaffold.drawer` — the other half of the `open_drawer`/
    /// `close_drawer` bridge.
    pub(crate) fn drawer_key(&self) -> GlobalKey<DrawerControllerState> {
        self.shared.drawer_key.clone()
    }

    /// The end-drawer counterpart of [`Self::drawer_key`].
    pub(crate) fn end_drawer_key(&self) -> GlobalKey<DrawerControllerState> {
        self.shared.end_drawer_key.clone()
    }

    /// Records whether `Scaffold.drawer` is currently configured (see
    /// `DrawerSlot::configured`). Called once per `Scaffold` build.
    pub(crate) fn set_has_drawer(&self, has_drawer: bool) {
        update_slot(&self.shared.drawer, |slot| slot.configured(has_drawer));
    }

    /// Records whether `Scaffold.end_drawer` is currently configured.
    pub(crate) fn set_has_end_drawer(&self, has_end_drawer: bool) {
        update_slot(&self.shared.end_drawer, |slot| {
            slot.configured(has_end_drawer)
        });
    }

    /// Records the drawer's report that it opened or closed (see
    /// `DrawerSlot::reported`) — the single source of truth
    /// `crate::Scaffold`'s dynamic slot order and `on_drawer_changed` relay
    /// both read.
    pub(crate) fn set_drawer_opened(&self, opened: bool) {
        update_slot(&self.shared.drawer, |slot| slot.reported(opened));
    }

    /// The end-drawer counterpart of [`Self::set_drawer_opened`].
    pub(crate) fn set_end_drawer_opened(&self, opened: bool) {
        update_slot(&self.shared.end_drawer, |slot| slot.reported(opened));
    }

    /// Whether [`crate::Scaffold::drawer`] is currently configured.
    #[must_use]
    pub fn has_drawer(&self) -> bool {
        self.shared.drawer.get() != DrawerSlot::Absent
    }

    /// Whether [`crate::Scaffold::end_drawer`] is currently configured.
    #[must_use]
    pub fn has_end_drawer(&self) -> bool {
        self.shared.end_drawer.get() != DrawerSlot::Absent
    }

    /// Whether the start-side drawer is currently open: never while
    /// [`crate::Scaffold::drawer`] is not configured.
    #[must_use]
    pub fn is_drawer_open(&self) -> bool {
        self.shared.drawer.get() == DrawerSlot::Open
    }

    /// Whether the end-side drawer is currently open: never while
    /// [`crate::Scaffold::end_drawer`] is not configured.
    #[must_use]
    pub fn is_end_drawer_open(&self) -> bool {
        self.shared.end_drawer.get() == DrawerSlot::Open
    }

    /// Opens the start-side drawer, closing the end-side drawer first if it
    /// is open.
    ///
    /// A no-op if no [`crate::Scaffold::drawer`] is mounted, or when called
    /// from inside the frame of the presentation that hosts it — the
    /// [`GlobalKey`] simply resolves to nothing.
    pub fn open_drawer(&self) {
        if self.is_end_drawer_open() {
            self.close_end_drawer();
        }
        let _ = self
            .shared
            .drawer_key
            .with_current_state(DrawerControllerState::open);
    }

    /// Closes the start-side drawer.
    pub fn close_drawer(&self) {
        let _ = self
            .shared
            .drawer_key
            .with_current_state(DrawerControllerState::close);
    }

    /// Opens the end-side drawer, closing the start-side drawer first if it
    /// is open.
    pub fn open_end_drawer(&self) {
        if self.is_drawer_open() {
            self.close_drawer();
        }
        let _ = self
            .shared
            .end_drawer_key
            .with_current_state(DrawerControllerState::open);
    }

    /// Closes the end-side drawer.
    pub fn close_end_drawer(&self) {
        let _ = self
            .shared
            .end_drawer_key
            .with_current_state(DrawerControllerState::close);
    }
}

/// Signature for [`DrawerController::on_open_changed`].
type DrawerCallback = Rc<dyn Fn(&mut EventContext<'_>, bool)>;
type BoundDrawerCallback = Rc<dyn Fn(bool)>;

/// Provides interactive behavior for [`Drawer`] content: open/close
/// animation, edge-swipe-to-open, drag-to-close, and the scrim. Built by
/// [`crate::Scaffold`] — rarely constructed directly.
#[derive(Clone, StatefulView)]
pub struct DrawerController {
    #[view(key)]
    key: GlobalKey<DrawerControllerState>,
    alignment: DrawerAlignment,
    child: BoxedView,
    panel_width: f64,
    is_open: bool,
    on_open_changed: Option<DrawerCallback>,
    scrim_color: Option<Color>,
    edge_drag_width: Option<f64>,
    enable_open_drag_gesture: bool,
    barrier_dismissible: bool,
    #[view(site)]
    site: CreationSite,
}

impl DrawerController {
    /// Creates a controller for `child` (typically a [`Drawer`]), keyed by
    /// `key` — `crate::Scaffold` keeps one long-lived key per slot so
    /// [`DrawerHandle`] can reach the mounted state later.
    #[must_use]
    #[track_caller]
    pub fn new(
        key: GlobalKey<DrawerControllerState>,
        alignment: DrawerAlignment,
        child: impl IntoView,
    ) -> Self {
        Self {
            key,
            alignment,
            child: child.into_view().boxed(),
            panel_width: DEFAULT_DRAWER_WIDTH,
            is_open: false,
            on_open_changed: None,
            scrim_color: None,
            edge_drag_width: None,
            enable_open_drag_gesture: true,
            barrier_dismissible: true,
            site: CreationSite::here(),
        }
    }

    /// The declared panel extent, capped by the laid-out available width for
    /// drag movement and velocity. A custom child must supply its own extent.
    /// Defaults to the panel width (304) before layout.
    #[must_use]
    pub fn panel_width(mut self, panel_width: f64) -> Self {
        self.panel_width = panel_width;
        self
    }

    /// Whether the drawer should render open. Primarily used by
    /// `crate::Scaffold` to reflect its own tracked opened-state back into a
    /// freshly (re)built controller. Ignored while the controller is
    /// mid-animation (an `is_animating` status guard).
    #[must_use]
    pub fn is_open(mut self, is_open: bool) -> Self {
        self.is_open = is_open;
        self
    }

    /// Called whenever the drawer opens or closes — via drag, fling,
    /// `open()`/`close()`, or the scrim tap.
    #[must_use]
    #[track_caller]
    pub fn on_open_changed<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, bool) -> R + 'static,
        R: EventOutcome,
    {
        self.on_open_changed = Some(value_callback(callback));
        self
    }

    /// Overrides the scrim color. Defaults to `Colors.black54`.
    #[must_use]
    pub fn scrim_color(mut self, color: Color) -> Self {
        self.scrim_color = Some(color);
        self
    }

    /// Overrides the closed-state edge-drag detection width. Defaults to
    /// `20.0` plus the ambient safe-area inset on the drawer's edge.
    #[must_use]
    pub fn edge_drag_width(mut self, width: f64) -> Self {
        self.edge_drag_width = Some(width);
        self
    }

    /// Whether the drawer can be opened with an edge-swipe from closed.
    /// Defaults to `true` on every platform — a **named divergence** from
    /// Flutter, which disables this on desktop platforms
    /// (`_buildDrawer`'s `isDesktop` check). FLUI has desktop as a primary
    /// target, not an edge case, so this crate exposes the choice
    /// directly instead of hardcoding a platform gate.
    #[must_use]
    pub fn enable_open_drag_gesture(mut self, enabled: bool) -> Self {
        self.enable_open_drag_gesture = enabled;
        self
    }

    /// Whether tapping the scrim closes the drawer. Defaults to `true`.
    #[must_use]
    pub fn barrier_dismissible(mut self, dismissible: bool) -> Self {
        self.barrier_dismissible = dismissible;
        self
    }
}

impl std::fmt::Debug for DrawerController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawerController")
            .field("alignment", &self.alignment)
            .field("panel_width", &self.panel_width)
            .field("is_open", &self.is_open)
            .field("enable_open_drag_gesture", &self.enable_open_drag_gesture)
            .field("barrier_dismissible", &self.barrier_dismissible)
            .finish_non_exhaustive()
    }
}

/// The interior-mutable state a [`DrawerController`] drives — separated from
/// [`DrawerControllerState`] so it can be `Rc`-cloned into gesture closures
/// while [`DrawerControllerState`] itself stays the single `&self` the
/// [`GlobalKey`] bridge and `ViewState` lifecycle both operate on.
struct DrawerControllerCore {
    /// Keeps the focus in the open panel.
    focus: DrawerFocus,
    controller: AnimationController,
    /// The open state `on_open_changed` was last called with, recorded by
    /// every report. It starts `false` regardless of the controller's initial
    /// value, so a drawer that starts open reports `true` the first time a
    /// drag nudges it.
    reported_open: Cell<bool>,
    /// The side the drawer is flush with, resolved in every `build` from the
    /// view's alignment and the ambient direction, so a gesture signs its
    /// movement by the side the panel is painted on.
    side: Cell<HorizontalSide>,
    panel_width: Cell<f64>,
    on_open_changed: RefCell<Option<BoundDrawerCallback>>,
    /// Rebuilds the drawer, for a drag that ends on a closed panel: no run
    /// starts or settles then, so no status change rebuilds it to drop the
    /// panel's content.
    rebuild: flui_sdk::view::RebuildHandle,
}

impl DrawerControllerCore {
    /// Rebuild the drawer to drop the panel it still shows over a closed
    /// position, which has no focus to hold.
    fn rebuild_closed(&self) {
        self.rebuild
            .schedule(flui_sdk::view::RebuildReason::AnimationTick);
        self.focus.follow(false);
    }

    fn replace_callback(&self, callback: Option<BoundDrawerCallback>) {
        let previous = self.on_open_changed.replace(callback);
        drop(previous);
    }

    fn is_closed(&self) -> bool {
        // Drawer progress is normalized to 0..=1. A stopped reverse run can
        // settle at an interior value; its phase does not mean the panel closed.
        // An opening run at zero must mount the panel before its first sample.
        self.controller.value() == 0.0 && !self.controller.is_animating()
    }

    /// Records `opened` as reported, then calls `on_open_changed` with it.
    fn notify_open_changed(&self, opened: bool) {
        self.reported_open.set(opened);
        let callback = self.on_open_changed.borrow().clone();
        if let Some(callback) = callback {
            callback(opened);
        }
    }

    /// The horizontal sign that opens the drawer: into the screen from its
    /// side.
    fn direction_factor(&self) -> f64 {
        self.side.get().inward()
    }

    /// Fires `on_open_changed` the instant the value lands on the other side
    /// of `0.5` from the state last reported by any of the three firing
    /// paths — this is the second.
    fn move_by(&self, primary_delta: f64) {
        let width = self.panel_width.get();
        if !width.is_finite() || width <= 0.0 {
            return;
        }
        let new_value = self.controller.value() + primary_delta / width * self.direction_factor();
        let _ = self.controller.set_value(new_value);

        let opened = self.controller.value() > 0.5;
        if opened != self.reported_open.get() {
            self.notify_open_changed(opened);
        }
    }

    /// Fires `on_open_changed` immediately when the fling threshold is
    /// crossed (the third firing path — independent of the value later
    /// crossing `0.5` as the fling animates).
    fn settle(&self, primary_velocity: f64) {
        if self.is_closed() {
            self.rebuild_closed();
            return;
        }
        let width = self.panel_width.get();
        if width.is_finite() && width > 0.0 && primary_velocity.abs() >= MIN_FLING_VELOCITY {
            let directed_velocity = primary_velocity * self.direction_factor();
            let _ = self.controller.fling_across(directed_velocity, width);
            self.settled(directed_velocity > 0.0);
        } else if self.controller.value() < 0.5 {
            self.close();
        } else {
            self.open();
        }
    }

    /// Only reachable from the open panel's gesture detector; the
    /// closed-state edge strip wires no drag `on_cancel`.
    fn handle_drag_cancel(&self) {
        if self.is_closed() {
            self.rebuild_closed();
            return;
        }
        if self.controller.is_animating() {
            return;
        }
        if self.controller.value() >= 1.0 && self.reported_open.get() {
            return;
        }
        if self.controller.value() < 0.5 {
            self.close();
        } else {
            self.open();
        }
    }

    /// Reports the end the drawer now goes to and moves the focus there. A drag that only
    /// crosses the middle reports and leaves the focus: it may cross it again.
    fn settled(&self, opened: bool) {
        let had_focus = self.focus.is_open();
        self.reported_open.set(opened);
        let mut failure = FirstPanic::new();
        failure.contain(|| self.notify_open_changed(opened));
        // The callback may have sent the drawer the other way.
        failure.contain(|| self.focus.follow(self.reported_open.get()));
        if self.focus.is_open() != had_focus {
            // A panel let go where it stands open starts no run that would rebuild it.
            self.rebuild
                .schedule(flui_sdk::view::RebuildReason::AnimationTick);
        }
        failure.resume();
    }

    /// Fires `on_open_changed` immediately — the first firing path,
    /// independent of the fling animation that follows.
    fn open(&self) {
        let _ = self.controller.fling(1.0);
        self.settled(true);
    }

    /// The mirror of [`Self::open`].
    fn close(&self) {
        let _ = self.controller.fling(-1.0);
        self.settled(false);
    }
}

/// State for a [`DrawerController`] — see [`DrawerHandle`] for how
/// `crate::Scaffold` reaches this from outside the tree via [`GlobalKey`].
pub struct DrawerControllerState {
    controller: DrivenController,
    core: Rc<DrawerControllerCore>,
    writer: WriterSource,
}

impl std::fmt::Debug for DrawerControllerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawerControllerState")
            .field("is_closed", &self.core.is_closed())
            .field("value", &self.core.controller.value())
            .finish_non_exhaustive()
    }
}

impl DrawerControllerState {
    /// Starts an animation to open the drawer — the [`GlobalKey`] entry
    /// point [`DrawerHandle::open_drawer`]/[`DrawerHandle::open_end_drawer`]
    /// call.
    pub(crate) fn open(&self) {
        self.core.open();
    }

    /// Starts an animation to close the drawer — the [`GlobalKey`] entry
    /// point [`DrawerHandle::close_drawer`]/[`DrawerHandle::close_end_drawer`]
    /// call.
    pub(crate) fn close(&self) {
        self.core.close();
    }
}

impl StatefulView for DrawerController {
    type State = DrawerControllerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let controller = AnimationController::builder(BASE_SETTLE_DURATION)
            .debug_label("Drawer.settle")
            .build_on(None);
        if self.is_open {
            let _ = controller.controller().set_value(1.0);
        }
        DrawerControllerState {
            writer: ctx.writer_source(),
            core: Rc::new(DrawerControllerCore {
                controller: controller.controller().clone(),
                reported_open: Cell::new(false),
                // `build` resolves the ambient direction before the first
                // gesture can reach the core.
                side: Cell::new(self.alignment.side(TextDirection::Ltr)),
                panel_width: Cell::new(self.panel_width),
                on_open_changed: RefCell::new(None),
                rebuild: ctx.rebuild_handle(),
                focus: DrawerFocus::new(ctx),
            }),
            controller,
        }
    }
}

impl ViewState<DrawerController> for DrawerControllerState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
        if self.core.controller.value() > 0.0 {
            self.core.focus.follow(true);
        }

        // Status changes rebuild the panel's admission as a run starts or
        // settles. Closed admission depends on position and run ownership;
        // render transitions consume value ticks without rebuilding the widget.
        let rebuild_for_status = self.core.rebuild.clone();
        self.core
            .controller
            .listen_status(std::rc::Rc::new(move |_status| {
                rebuild_for_status.schedule(flui_sdk::view::RebuildReason::AnimationTick);
            }))
            .forget();
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        if let Err(error) = self
            .controller
            .rebind(AnimationRegistryScope::maybe_of(ctx).as_ref())
        {
            tracing::error!(%error, "Drawer lost its frame registry");
        }
    }

    fn did_update_view(&mut self, old_view: &DrawerController, new_view: &DrawerController) {
        // Direct manipulation keeps an interior value in a directional phase
        // without owning a run. Preserve that phase while dragging so Scaffold's
        // threshold callback cannot feed `is_open` back into this state and snap
        // the panel to an endpoint.
        if self.core.controller.status().is_directional() {
            return;
        }
        if new_view.is_open != old_view.is_open {
            let _ = self
                .core
                .controller
                .set_value(if new_view.is_open { 1.0 } else { 0.0 });
            self.core.focus.follow(new_view.is_open);
        }
    }

    fn build(&self, view: &DrawerController, ctx: &dyn BuildContext) -> impl IntoView {
        self.core.panel_width.set(view.panel_width);
        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        let side = view.alignment.side(direction);
        self.core.side.set(side);
        let writer = self.writer.clone();
        let callback = view.on_open_changed.clone().map(|callback| {
            Rc::new(move |opened| writer.write(|ctx| callback(ctx, opened))) as Rc<dyn Fn(bool)>
        });
        self.core.replace_callback(callback);

        let side_inset = side.inset(&MediaQuery::of(ctx).padding());
        let drag_area_width = view.edge_drag_width.unwrap_or(EDGE_DRAG_WIDTH + side_inset);

        let core = Rc::clone(&self.core);
        let view = view.clone();
        let dismiss_label = WidgetsMessages::DISMISS.resolve(ctx);
        LayoutBuilder::new(move |_ctx, constraints| {
            core.panel_width
                .set(view.panel_width.min(constraints.max_width));
            drawer_surface(&core, &view, side, drag_area_width, &dismiss_label)
        })
    }

    fn dispose(&mut self) {
        let mut failure = FirstPanic::new();
        failure.contain(|| self.core.focus.follow(false));
        failure.contain(|| self.core.replace_callback(None));
        failure.contain(|| self.controller.dispose());
        failure.resume();
    }
}

/// One contact owner survives the edge strip becoming the open panel.
/// Only its child and hit extent change; the captured route stays alive.
fn drawer_surface(
    core: &Rc<DrawerControllerCore>,
    view: &DrawerController,
    side: HorizontalSide,
    drag_area_width: f64,
    dismiss_label: &MessageText,
) -> impl IntoView + use<> {
    let closed = core.is_closed();
    let content = if closed {
        let width = if view.enable_open_drag_gesture {
            drag_area_width
        } else {
            0.0
        };
        SizedBox::new(width, f64::INFINITY).into_view().boxed()
    } else {
        open_panel(core, view, side, dismiss_label)
            .into_view()
            .boxed()
    };
    let down_core = Rc::clone(core);
    let move_core = Rc::clone(core);
    let settle_core = Rc::clone(core);
    let cancel_core = Rc::clone(core);
    // `Align` measures its child against LOOSE constraints (0..available),
    // even though the scaffold's own drawer slot is tight — a
    // `SizedBox::width` (height passed through) would collapse to zero
    // height under that looseness. Forcing `f64::INFINITY` clamps to
    // whatever height Align's loose upper bound actually is (the slot's
    // full, bounded height — Scaffold's own `size` already requires
    // bounded constraints from ITS parent, so this is never truly
    // unbounded) — a `SizedBox(height: f64::INFINITY)`; the
    // unbounded-height guard is skipped as a named
    // simplification (see the type docs).
    let detector = GestureDetector::new();
    let detector = if closed {
        // The page draws that control, and an audit takes the word for it: an `AppBar` implies none.
        detector
            .gestures_offered_by("the control that opens the drawer (`DrawerHandle::open_drawer`)")
    } else if view.barrier_dismissible {
        detector.gestures_offered_by("the scrim beside the panel and Escape")
    } else {
        detector
    };
    let surface = Align::new(side.center_alignment()).child(
        detector
            .drag(
                DragSlot::horizontal()
                    .on_down(move |_ctx, _details| {
                        let _ = down_core.controller.stop();
                    })
                    .on_update(move |_ctx, details| move_core.move_by(details.primary_delta))
                    .on_end(move |_ctx, details| {
                        settle_core.settle(match details.reason {
                            GestureEndReason::Completed => {
                                details.fling_velocity().pixels_per_second.dx
                            }
                            GestureEndReason::Cancelled => 0.0,
                        });
                    })
                    .on_cancel(move |_ctx| cancel_core.handle_drag_cancel()),
            )
            .behavior(if closed {
                HitTestBehavior::Translucent
            } else {
                HitTestBehavior::DeferToChild
            })
            .child(content),
    );
    // The page is not read while the panel has the focus. While a finger brings the panel out, and as it goes
    // back, the focus is in the page.
    BlockSemantics::new()
        .blocking(core.focus.is_open())
        .child(surface)
}

/// The open-state scrim and panel below the retained contact owner.
fn open_panel(
    core: &Rc<DrawerControllerCore>,
    view: &DrawerController,
    side: HorizontalSide,
    dismiss_label: &MessageText,
) -> impl IntoView {
    let animation: Rc<dyn Animation<f64>> = Rc::new(core.controller.clone());
    let mut scrim_detector = GestureDetector::new();
    if view.barrier_dismissible {
        let close_core = Rc::clone(core);
        scrim_detector = scrim_detector.on_tap(move |_ctx| close_core.close());
    }
    // `Stack` gives a non-positioned child LOOSE constraints (the default
    // `StackFit.loose`) — a bare `ColoredBox` (no size of its own)
    // collapses to zero under that looseness, same as the edge strip's
    // `SizedBox` needed `f64::INFINITY` above. `SizedBox::expand` clamps to
    // the Stack's own (bounded — the drawer slot is always tight) size, so
    // the scrim genuinely covers, and is tappable across, the whole area.
    let scrim = scrim_detector.child(
        FadeTransition::new(Rc::clone(&animation))
            .child(SizedBox::expand().child(ColoredBox::new(view.scrim_color.unwrap_or(BLACK54)))),
    );
    // A button beside the panel: Escape does the same.
    let scrim = if view.barrier_dismissible {
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label(dismiss_label)
            .keyboard_shortcut("Escape")
            .child(scrim)
            .boxed()
    } else {
        scrim.boxed()
    };
    let dismiss = view.barrier_dismissible.then(|| {
        let close_core = Rc::clone(core);
        move || close_core.close()
    });
    let position = Tween::new(
        TranslationFraction::new(-side.inward(), 0.0),
        TranslationFraction::ZERO,
    )
    .animate(animation);
    let panel = Align::new(side.center_alignment()).child(
        SlideTransition::new(Rc::new(position))
            .child(core.focus.host(view.child.clone().boxed(), dismiss)),
    );

    DrawerSideScope {
        side,
        // The scrim is under the panel and read after it.
        child: Stack::new(vec![
            scrim,
            Semantics::new().reading_rank(-1).child(panel).boxed(),
        ])
        .boxed(),
    }
}

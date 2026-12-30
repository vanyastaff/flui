//! The plain popup menu: shows a [`MenuRequest`] as a popup route on the
//! nearest navigator, placed at the pointer that opened
//! it or below its anchor, with a focus trap, the focus restored on close,
//! Escape and a tap outside as dismissal (and, where the screen reader dismisses
//! through the barrier, its button named by the localized "Dismiss menu"), and
//! the page below hidden from assistive technology while it is open.
//! [`ContextMenuArea`](crate::ContextMenuArea), [`MenuAnchor`](crate::MenuAnchor)
//! and the selection popup present their menus through it.
//!
//! The menu is a panel of rows, one per command, each labelled by its
//! command, drawn as a [`MenuStyle`] says: plain unless the caller gives one.

mod submenus;

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{EdgeInsets, Offset, Point, Rect};
use flui_foundation::{Subscription, TextDirection, ValueKey};
use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{CrossAxisAlignment, MainAxisSize, SubtreeAnchor};
use flui_painting::AlignmentDirectional;
use flui_painting::paint::ImageFilter;
use flui_painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_painting::typography::TextStyle;
use flui_platform::input::keyboard::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use flui_platform::input::pointer::PointerKind;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::pipeline::PipelineCell;
use flui_view::prelude::*;
use flui_view::{BoxedView, RebuildHandle, RebuildReason, WindowSubscription};

use crate::anchored_box::AnchoredBox;
use crate::interaction::focus_reveal::FocusRevealScope;
use crate::interaction::{
    Action, ActionOutcome, Actions, ActivateIntent, ActivationPressIntent, Asker,
    ButtonActivateIntent, Focus, FocusRing, GestureDetector, Intent, LineShows, Menu, MenuItem,
    MenuLine, MenuPresenter, MenuRequest, MouseRegion, Shortcuts, SingleActivator, begins_with,
};
use crate::localization::{BoxedWidgetsLocalizations, Directionality};
use crate::navigator::anchored_page::{AnchorRect, OnPopupSurface, PageAnchor};
use crate::navigator::modal_route::BarrierName;
use crate::navigator::{NavigatorHandle, PageHandle, PopupRoute, RouteId};
use crate::surface_point::surface_point_in_root;
use crate::{
    Align, BackdropFilter, Center, ClipRRect, ColoredBox, Column, ConstrainedBox, DecoratedBox,
    ExcludeSemantics, Expanded, IntrinsicWidth, NoFit, Padding, PlacementAlignment, PlacementSide,
    PopupOrigin, PopupPlacement, Row, ScrollListener, SelectionMenu, SelectionPopup, Semantics,
    SingleChildScrollView, Text, ToolbarItems, ToolbarPlacementWatch,
};
use flui_foundation::RenderId;
use flui_semantics::{HasPopup, SemanticsRole, Toggled};
use flui_view::environment::{GestureArenaScope, PlatformConvention};

pub(crate) use submenus::Submenus;
use submenus::{Opener, SubmenuLayer};

// ============================================================================
// Opening and closing
// ============================================================================

/// The menu an area has open, shared by the area and the menu's page.
#[derive(Default)]
pub(crate) struct MenuSession {
    open: RefCell<Option<Rc<OpenMenu>>>,
    /// The element that shows whether a menu is open, rebuilt each time a
    /// menu opens or closes, however it closed.
    watcher: Option<RebuildHandle>,
}

/// One shown menu: the navigator it is a route of, and that route.
struct OpenMenu {
    navigator: NavigatorHandle,
    route: Cell<Option<RouteId>>,
}

impl MenuSession {
    /// A session that rebuilds `watcher` each time a menu opens or closes.
    pub(crate) fn watched_by(watcher: RebuildHandle) -> Self {
        Self {
            open: RefCell::default(),
            watcher: Some(watcher),
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }

    /// Put `next` in place of the open menu, telling the watcher when that
    /// opens or closes one. The outgoing menu drops after the borrow ends.
    fn replace(&self, next: Option<Rc<OpenMenu>>) -> Option<Rc<OpenMenu>> {
        let was_open = self.is_open();
        let now_open = next.is_some();
        let outgoing = self.open.replace(next);
        if was_open != now_open
            && let Some(watcher) = &self.watcher
        {
            watcher.schedule(RebuildReason::StateChange);
        }
        outgoing
    }

    fn is_current(&self, menu: &Rc<OpenMenu>) -> bool {
        self.open
            .borrow()
            .as_ref()
            .is_some_and(|open| Rc::ptr_eq(open, menu))
    }

    /// Close whatever menu is open, removing its route.
    pub(crate) fn close_current(&self) {
        let open = self.replace(None);
        if let Some(open) = open
            && let Some(route) = open.route.get()
        {
            let _ = open.navigator.remove_route(route);
        }
    }

    /// Close `menu` if it is the one open.
    fn close(&self, menu: &Rc<OpenMenu>) {
        if self.is_current(menu) {
            self.close_current();
        }
    }

    /// `menu`'s route is gone (dismissed, or removed with its navigator).
    fn closed(&self, menu: &Rc<OpenMenu>) {
        if self.is_current(menu) {
            let outgoing = self.replace(None);
            drop(outgoing);
        }
    }
}

/// Shows an area's menu requests.
#[derive(Clone)]
pub(crate) struct Presenter {
    pub(crate) session: Rc<MenuSession>,
    pub(crate) navigator: Option<NavigatorHandle>,
    pub(crate) anchor: SubtreeAnchor,
    pub(crate) owner: Option<PipelineCell>,
    pub(crate) direction: TextDirection,
    /// How the menu looks; `None` for the theme-free look.
    pub(crate) style: Option<Rc<MenuStyle>>,
    /// How the menu stands off its anchor: `dx` along the reading
    /// direction, `dy` the gap on whichever side it opens.
    pub(crate) offset: Offset<f64>,
    /// The route's name, for diagnostics.
    pub(crate) name: &'static str,
}

impl Presenter {
    pub(crate) fn present(&self, request: MenuRequest) {
        let Some(navigator) = self.navigator.clone() else {
            tracing::warn!(
                target: "flui.a11y",
                "a menu has no Navigator above it, so it cannot open"
            );
            return;
        };
        self.session.close_current();
        let anchor = AnchorRect::new(self.anchor_rect(&navigator, request.position()));
        let _ = self.show(&navigator, anchor, |close, submenus| {
            let style = self.style.clone();
            MenuPanel::new(request.menu(), self.direction, style, close, submenus).boxed()
        });
    }

    /// Push the route of a menu that hangs from `anchor`, whose page `page`
    /// makes, given what closes it and where its submenus open. Whether the
    /// menu is open.
    pub(crate) fn show(
        &self,
        navigator: &NavigatorHandle,
        anchor: AnchorRect,
        page: impl FnOnce(CloseMenu, &Rc<Submenus>) -> BoxedView,
    ) -> bool {
        let menu = Rc::new(OpenMenu {
            navigator: navigator.clone(),
            route: Cell::new(None),
        });
        let close = Rc::new({
            let (session, menu) = (Rc::clone(&self.session), Rc::clone(&menu));
            move || session.close(&menu)
        });
        let submenus = Submenus::new(navigator.clone(), self.owner.clone());
        let page = MenuPage {
            session: Rc::clone(&self.session),
            menu: Rc::clone(&menu),
            page: page(close, &submenus),
        };
        let mut anchor = PageAnchor::new(anchor, menu_placement(), self.direction);
        let of = anchor.popup.clone();
        anchor.beside = Some(SubmenuLayer { submenus, of }.boxed());
        // Flutter 3.50.1's `showMenu` names its barrier
        // `MaterialLocalizations.menuDismissLabel`. The route reads the string
        // where it builds the barrier, so a menu that is never opened reads no
        // localizations.
        let route = PopupRoute::<()>::new(move |_ctx, _animation, _secondary| page.clone().boxed())
            .hung_from(anchor)
            .barrier_dismissible(true)
            .barrier_name(BarrierName::DismissMenu)
            .transition_duration(Duration::ZERO)
            .reverse_transition_duration(Duration::ZERO)
            .named(self.name);
        // The session has the menu before the push, which moves the focus:
        // where a listener of the application panics then, the route is on the
        // screen, and its page names it to the session as it mounts.
        let outgoing = self.session.replace(Some(Rc::clone(&menu)));
        drop(outgoing);
        let Some(route) = navigator.push_identified(route) else {
            self.session.closed(&menu);
            return false;
        };
        menu.route.set(Some(route));
        if !self.session.is_current(&menu) {
            // A listener closed it during the push.
            let _ = navigator.remove_route(route);
            return false;
        }
        true
    }

    /// The rectangle a menu opened at `pointer`, or else at the area, hangs
    /// from, in the overlay's space.
    pub(crate) fn anchor_rect(
        &self,
        navigator: &NavigatorHandle,
        pointer: Option<Offset<f64>>,
    ) -> Rect {
        self.offset_anchor(self.anchor_in_overlay(navigator, pointer))
    }

    /// The anchor the menu hangs from, `offset` applied: moved by `dx`
    /// towards the reading direction's trailing side, and `dy` away from
    /// it on both sides, so the gap is the same whether the menu opens
    /// below or flips above. A negative `dy` that would turn the rectangle
    /// inside out leaves a line through its middle.
    fn offset_anchor(&self, anchor: Rect) -> Rect {
        let dx = match self.direction {
            TextDirection::Ltr => self.offset.dx,
            TextDirection::Rtl => -self.offset.dx,
        };
        let shifted = anchor.translate_offset(Offset::new(dx, 0.0));
        let (top, bottom) = (
            shifted.top() - self.offset.dy,
            shifted.bottom() + self.offset.dy,
        );
        let (top, bottom) = if top <= bottom {
            (top, bottom)
        } else {
            let middle = f64::midpoint(shifted.top(), shifted.bottom());
            (middle, middle)
        };
        Rect::from_ltwh(shifted.left(), top, shifted.width(), bottom - top)
    }

    /// Where the menu hangs from, in the navigator overlay's space: the
    /// pointer that opened it, or else the area's bounds.
    fn anchor_in_overlay(&self, navigator: &NavigatorHandle, pointer: Option<Offset<f64>>) -> Rect {
        let overlay = navigator.overlay().render_id();
        let owner = self.owner.as_ref();
        let in_root = match pointer {
            Some(at) => owner
                .and_then(|owner| surface_point_in_root(owner, &self.anchor, at))
                .or(Some(at))
                .map(|at| Rect::from_ltwh(at.dx, at.dy, 0.0, 0.0)),
            None => owner.and_then(|owner| rect_in_root(owner, &self.anchor)),
        };
        let Some(in_root) = in_root else {
            return Rect::from_ltwh(0.0, 0.0, 0.0, 0.0);
        };
        let in_overlay = owner.zip(overlay);
        let in_overlay =
            in_overlay.and_then(|(owner, overlay)| rect_in_overlay(owner, overlay, in_root));
        in_overlay.unwrap_or(in_root)
    }
}

/// The bounds of what `shown` is on, in the root's coordinates.
fn rect_in_root(owner: &PipelineCell, shown: &SubtreeAnchor) -> Option<Rect> {
    let area = shown.get()?;
    owner
        .try_with_layout(|owner| {
            let size = owner.box_size(area)?;
            let transform = owner.transform_to(area, owner.root_id()?)?;
            Some(transform.transform_rect(&Rect::from_ltwh(0.0, 0.0, size.width, size.height)))
        })
        .flatten()
}

/// `in_root` in the coordinates of `overlay`.
fn rect_in_overlay(owner: &PipelineCell, overlay: RenderId, in_root: Rect) -> Option<Rect> {
    owner
        .try_with_layout(|owner| {
            let corner = |x: f64, y: f64| owner.global_to_local(overlay, Point::new(x, y), None);
            let top_left = corner(in_root.left(), in_root.top())?;
            let bottom_right = corner(in_root.right(), in_root.bottom())?;
            Some(Rect::from_points(top_left, bottom_right))
        })
        .flatten()
}

// ============================================================================
// The menu
// ============================================================================

/// Where the menu goes on its popup's monitor or output, or else inside the
/// overlay less the keyboard and the safe
/// area: hanging from its anchor towards the reading direction's trailing
/// side and down, flipped across the anchor on an axis without room (over
/// the anchor until under it has room to spare again), then kept inside the
/// area. A menu with room on neither side keeps its size on the side with
/// more room and may cover its anchor.
fn menu_placement() -> PopupPlacement {
    PopupPlacement::new(PlacementSide::Below)
        .fallback(PlacementSide::Above)
        .alignment(PlacementAlignment::Start)
        .no_fit(NoFit::Overlap)
}

/// How a popup menu looks: its surface, the room around its items, its
/// width, and each item's height, padding, label and hover.
///
/// [`MenuStyle::new`] is the theme-free look every menu of this crate has
/// unless given another: a white surface, 4 above and below the items, as
/// wide as the widest item, each item at least the touch target tall with
/// its label 12 from the sides and 8 from the top and bottom, in black,
/// with no hover. The design packages give their own.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuStyle {
    surface: BoxDecoration,
    backdrop: Option<ImageFilter>,
    padding: EdgeInsets,
    width: Option<f64>,
    item_height: Option<f64>,
    item_padding: EdgeInsets,
    hover: Option<Color>,
    hover_label: Option<Color>,
    item_radius: Option<BorderRadius>,
    label: TextStyle,
    key: TextStyle,
    disabled: Color,
    separator: Color,
}

impl Default for MenuStyle {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuStyle {
    /// The theme-free look.
    #[must_use]
    pub fn new() -> Self {
        Self {
            surface: BoxDecoration::with_color(MENU_SURFACE),
            backdrop: None,
            padding: EdgeInsets::symmetric(4.0, 0.0),
            width: None,
            item_height: None,
            item_padding: EdgeInsets::symmetric(8.0, 12.0),
            hover: None,
            hover_label: None,
            item_radius: None,
            label: TextStyle::default().with_color(MENU_LABEL),
            key: TextStyle::default().with_color(MENU_KEY),
            disabled: MENU_DISABLED,
            separator: MENU_SEPARATOR,
        }
    }

    /// The surface under the items: its colour, border, corners and shadow.
    #[must_use]
    pub fn surface(mut self, decoration: BoxDecoration) -> Self {
        self.surface = decoration;
        self
    }

    /// Filters what lies behind the surface, within its corners, for a surface
    /// whose colour lets it through: the frosted glass of a desktop menu.
    ///
    /// A menu past the window's edge stands on a surface of its own, which has
    /// nothing behind it to filter: there the surface's colour is drawn opaque.
    #[must_use]
    pub fn backdrop(mut self, filter: ImageFilter) -> Self {
        self.backdrop = Some(filter);
        self
    }

    /// The room between the surface's edge and the items. A side that is
    /// not finite and positive is none.
    #[must_use]
    pub fn padding(mut self, padding: EdgeInsets) -> Self {
        self.padding = room(padding);
        self
    }

    /// The menu's width, padding included, in place of the widest item's.
    /// A width that is not finite and positive is ignored.
    #[must_use]
    pub fn width(mut self, width: f64) -> Self {
        self.width = (width.is_finite() && width > 0.0).then_some(width);
        self
    }

    /// Each item's least height, in place of the touch target's: rows shorter
    /// than that are harder to hit by touch. A row grows with a label that needs
    /// more, at a larger text size or on two lines. A height that is not finite
    /// and positive is ignored.
    #[must_use]
    pub fn item_height(mut self, height: f64) -> Self {
        self.item_height = (height.is_finite() && height > 0.0).then_some(height);
        self
    }

    /// The room between an item's edge and its label. A side that is not
    /// finite and positive is none.
    #[must_use]
    pub fn item_padding(mut self, padding: EdgeInsets) -> Self {
        self.item_padding = room(padding);
        self
    }

    /// The colour an item takes under a mouse pointer.
    #[must_use]
    pub fn hover(mut self, color: Color) -> Self {
        self.hover = Some(color);
        self
    }

    /// The colour of an item's label, mark and key while the item has its
    /// [`hover`](Self::hover) colour, in place of their own.
    #[must_use]
    pub fn hover_label(mut self, color: Color) -> Self {
        self.hover_label = Some(color);
        self
    }

    /// The corners of an item's hover colour.
    #[must_use]
    pub fn item_radius(mut self, radius: BorderRadius) -> Self {
        self.item_radius = Some(radius);
        self
    }

    /// The labels' style. A style without a fill keeps the menu's black,
    /// so an app's text colour, chosen for its own background, cannot make
    /// a label vanish on the menu's.
    #[must_use]
    pub fn label(mut self, style: TextStyle) -> Self {
        self.label = if style.fill().is_some() {
            style
        } else {
            style.with_color(MENU_LABEL)
        };
        self
    }

    /// The style of the key an item shows at its trailing edge. A style
    /// without a fill keeps the menu's grey, as for [`label`](Self::label).
    #[must_use]
    pub fn key(mut self, style: TextStyle) -> Self {
        self.key = if style.fill().is_some() {
            style
        } else {
            style.with_color(MENU_KEY)
        };
        self
    }

    /// The colour of an item's label, mark and key while its command cannot
    /// run.
    #[must_use]
    pub fn disabled(mut self, color: Color) -> Self {
        self.disabled = color;
        self
    }

    /// The colour of the line between two groups of items.
    #[must_use]
    pub fn separator(mut self, color: Color) -> Self {
        self.separator = color;
        self
    }
}

/// The label's, the mark's and the key's styles of one item.
struct RowText {
    label: TextStyle,
    key: TextStyle,
}

impl MenuStyle {
    /// The styles of an item that is `enabled` or not, and has the hover
    /// colour when `lit`.
    fn text(&self, enabled: bool, lit: bool) -> RowText {
        let color = if enabled {
            self.hover_label.filter(|_| lit)
        } else {
            Some(self.disabled)
        };
        let shown = |style: &TextStyle| match color {
            Some(color) => style.clone().with_color(color),
            None => style.clone(),
        };
        RowText {
            label: shown(&self.label),
            key: shown(&self.key),
        }
    }
}

/// `insets` with each side that is not finite and positive made zero.
pub(crate) fn room(insets: EdgeInsets) -> EdgeInsets {
    insets.map(|side| {
        if side.is_finite() && *side > 0.0 {
            *side
        } else {
            0.0
        }
    })
}

/// An item of an open menu, with whether its command can run. That is asked
/// as the menu opens, before the menu takes the focus, or by a menu bar
/// before the bar took it: a text field asked
/// while the focus is in the menu answers for a field without it, and the
/// focus is back in the field before the command is performed. After that the
/// action is asked when it says that it changed, and when its item is chosen
/// while it cannot run, for an action that says nothing.
struct ShownItem {
    item: MenuItem,
    enabled: Cell<bool>,
    asker: Asker,
    /// The row that shows the item, once it is built.
    row: RefCell<Option<RebuildHandle>>,
    /// The listener on the action's signal, for as long as the menu is open.
    changes: Cell<Option<Subscription>>,
}

impl ShownItem {
    fn of(item: &MenuItem) -> Rc<Self> {
        let shown = Rc::new(Self {
            item: item.clone(),
            enabled: Cell::new(false),
            asker: Asker::default(),
            row: RefCell::new(None),
            changes: Cell::new(None),
        });
        // The listener stands before the first answer, so no change falls
        // between the two.
        if let Some(changes) = item.enablement_changes() {
            let told = Rc::downgrade(&shown);
            shown.changes.set(Some(changes.listen(Rc::new(move || {
                if let Some(shown) = told.upgrade() {
                    shown.ask();
                }
            }))));
        }
        shown.ask_by(MenuItem::opens_enabled);
        shown
    }

    /// Ask the action, and build the row again if it answers otherwise.
    fn ask(&self) {
        self.ask_by(MenuItem::is_enabled);
    }

    fn ask_by(&self, question: fn(&MenuItem) -> bool) {
        let Some(enabled) = self.asker.ask(|| question(&self.item)) else {
            return;
        };
        if self.enabled.replace(enabled) != enabled
            && let Some(row) = &*self.row.borrow()
        {
            row.schedule(RebuildReason::StateChange);
        }
    }

    /// Whether choosing the item performs its command.
    fn can_run(&self) -> bool {
        if !self.enabled.get() {
            self.ask();
        }
        self.enabled.get()
    }
}

impl std::ops::Deref for ShownItem {
    type Target = MenuItem;

    fn deref(&self) -> &MenuItem {
        &self.item
    }
}

impl fmt::Debug for ShownItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShownItem")
            .field("item", &self.item)
            .field("enabled", &self.enabled.get())
            .finish_non_exhaustive()
    }
}

/// Closes the menu a page belongs to.
pub(crate) type CloseMenu = Rc<dyn Fn()>;

/// A menu's page, which its route places: it tells the session that the menu
/// is gone, however its route left.
#[derive(Clone, StatefulView)]
struct MenuPage {
    session: Rc<MenuSession>,
    menu: Rc<OpenMenu>,
    page: BoxedView,
}

struct MenuPageState {
    session: Rc<MenuSession>,
    menu: Rc<OpenMenu>,
    _window: Option<WindowSubscription>,
}

/// Runs `left` each time the window of `ctx` stops being the one the user works
/// in, for as long as the answer is held. None without a window.
pub(crate) fn as_the_user_leaves(
    ctx: &dyn LifecycleContext,
    left: impl Fn() + 'static,
) -> Option<WindowSubscription> {
    let window = ctx.window()?;
    let was_active = Cell::new(window.state().ok()?.focus.is_active());
    let (_, subscription) = window
        .subscribe(move |state| {
            let is_active = state.focus.is_active();
            if was_active.replace(is_active) && !is_active {
                left();
            }
        })
        .ok()?;
    Some(subscription)
}

impl StatefulView for MenuPage {
    type State = MenuPageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        if self.menu.route.get().is_none() {
            let page = PageHandle::get_of(ctx);
            self.menu.route.set(page.map(|page| page.route()));
        }
        // The menu was closed before its page was built, when nobody knew its
        // route: a listener of the application panicked during the push.
        if !self.session.is_current(&self.menu)
            && let Some(route) = self.menu.route.get()
            && let Some(frame) = ctx.post_frame_handle()
        {
            let navigator = self.menu.navigator.clone();
            let _ = frame.schedule(move |_: &_| {
                let _ = navigator.remove_route(route);
            });
        }
        let open = (Rc::downgrade(&self.session), Rc::downgrade(&self.menu));
        let left = move || {
            if let (Some(session), Some(menu)) = (open.0.upgrade(), open.1.upgrade()) {
                session.close(&menu);
            }
        };
        MenuPageState {
            session: Rc::clone(&self.session),
            menu: Rc::clone(&self.menu),
            _window: as_the_user_leaves(ctx, left),
        }
    }
}

impl ViewState<MenuPage> for MenuPageState {
    fn dispose(&mut self) {
        self.session.closed(&self.menu);
    }

    fn build(&self, view: &MenuPage, _ctx: &dyn BuildContext) -> impl IntoView {
        view.page.clone()
    }
}

/// What the panels of one menu and of its submenus have in common.
#[derive(Clone)]
struct PanelLook {
    /// The area's reading direction, which the overlay need not share.
    direction: TextDirection,
    style: Rc<MenuStyle>,
    close: CloseMenu,
}

/// What one line of a panel shows.
#[derive(Clone)]
enum RowOf {
    /// The item at this place of the panel's items.
    Item(usize),
    Submenu(Rc<Opener>),
}

struct PanelLine {
    starts_group: bool,
    node: Rc<FocusNode>,
    of: RowOf,
}

/// The panel of a menu's lines.
#[derive(Clone, StatefulView)]
pub(crate) struct MenuPanel {
    #[view(key)]
    key: ValueKey<usize>,
    /// The items of the whole menu, whose keys perform them from any panel.
    items: Rc<[Rc<ShownItem>]>,
    lines: Rc<[PanelLine]>,
    look: PanelLook,
    /// Whether the first line takes the focus as the panel is built.
    enters: bool,
    submenus: Rc<Submenus>,
    /// Its place among the open menus: the root's is 0.
    depth: usize,
    place: SubtreeAnchor,
}

impl MenuPanel {
    /// The panel of `menu`, whose items are asked now whether they can run.
    pub(crate) fn new(
        menu: &Menu,
        direction: TextDirection,
        style: Option<Rc<MenuStyle>>,
        close: CloseMenu,
        submenus: &Rc<Submenus>,
    ) -> Self {
        let items = menu.items.iter().map(ShownItem::of).collect();
        let look = PanelLook {
            direction,
            style: style.unwrap_or_else(|| Rc::new(MenuStyle::new())),
            close,
        };
        Self::of_lines(&menu.lines, &items, look, 0, submenus)
    }

    /// The panel of `lines` of the menu that has `items`.
    fn of_lines(
        lines: &[MenuLine],
        items: &Rc<[Rc<ShownItem>]>,
        look: PanelLook,
        depth: usize,
        submenus: &Rc<Submenus>,
    ) -> Self {
        let place = SubtreeAnchor::new();
        let lines = lines.iter().map(|line| {
            let (node, of) = match &line.shows {
                LineShows::Item(at) => (FocusNode::with_debug_label("menu item"), RowOf::Item(*at)),
                LineShows::Submenu(label, lines) => {
                    let opener = Rc::new(Opener::new(
                        Rc::clone(label),
                        Rc::clone(lines),
                        Rc::clone(items),
                        depth,
                        look.clone(),
                        place.clone(),
                        Rc::clone(submenus),
                    ));
                    (Rc::clone(&opener.node), RowOf::Submenu(opener))
                }
            };
            PanelLine {
                starts_group: line.starts_group,
                node,
                of,
            }
        });
        Self {
            key: ValueKey::new(0),
            items: Rc::clone(items),
            lines: lines.collect(),
            look,
            enters: false,
            submenus: Rc::clone(submenus),
            depth,
            place,
        }
    }

    /// The panel as the `nth` a page shows, one after the other.
    pub(crate) fn nth(mut self, nth: usize) -> Self {
        self.key = ValueKey::new(nth);
        self
    }

    /// The panel with the focus on its first line, for a menu a key opened.
    pub(crate) fn entered(mut self, enters: bool) -> Self {
        self.enters = enters;
        self
    }

    /// Give the focus to the first line of the panel, which is shown.
    fn enter(&self) {
        if let Some(line) = self.lines.first() {
            let _ = line.node.request_focus();
        }
    }

    fn has_focus(&self) -> bool {
        self.lines.iter().any(|line| line.node.has_focus())
    }

    /// Whether the pointer's way over the panel matters: only a submenu opens
    /// and closes by it.
    fn follows_pointer(&self) -> bool {
        self.depth > 0 || self.has_submenu()
    }

    fn has_submenu(&self) -> bool {
        (self.lines.iter()).any(|line| matches!(line.of, RowOf::Submenu(_)))
    }

    /// The label of `line`.
    fn label<'a>(&'a self, line: &'a PanelLine) -> &'a str {
        match &line.of {
            RowOf::Item(at) => self.items[*at].label(),
            RowOf::Submenu(opener) => &opener.label,
        }
    }

    /// A key the panel's own shortcuts left: one that opens or closes a
    /// submenu, or a letter, which goes to the next line that begins with it.
    fn key(&self, event: &KeyEvent) -> KeyEventResult {
        if let Some(typed) = typed(event) {
            let focused = self.lines.iter().position(|line| line.node.has_focus());
            let labels = self.lines.iter().map(|line| self.label(line));
            let Some(next) = begins_with(labels, focused, typed) else {
                return KeyEventResult::Ignored;
            };
            self.submenus.close_from(self.depth);
            let _ = self.lines[next].node.request_focus();
            return KeyEventResult::Handled;
        }
        let held = [
            Modifiers::CONTROL,
            Modifiers::ALT,
            Modifiers::META,
            Modifiers::SHIFT,
        ];
        if !matches!(event.state, KeyState::Down(_))
            || held.iter().any(|&key| event.modifiers.contains(key))
        {
            return KeyEventResult::Ignored;
        }
        let (into, out) = match self.look.direction {
            TextDirection::Ltr => (NamedKey::ArrowRight, NamedKey::ArrowLeft),
            TextDirection::Rtl => (NamedKey::ArrowLeft, NamedKey::ArrowRight),
        };
        let Key::Named(key) = event.key else {
            return KeyEventResult::Ignored;
        };
        if key == into {
            let mut focused = self.lines.iter().filter(|line| line.node.has_focus());
            if let Some(RowOf::Submenu(opener)) = focused.next().map(|line| &line.of) {
                opener.open(true);
                return KeyEventResult::Handled;
            }
        } else if key == NamedKey::Escape && self.submenus.has_open(self.depth) {
            self.submenus.close_from(self.depth);
            return KeyEventResult::Handled;
        } else if (key == out || key == NamedKey::Escape)
            && let Some(of) = self.depth.checked_sub(1)
        {
            self.submenus.close_from(of);
            return KeyEventResult::Handled;
        }
        if key == into || key == out {
            self.submenus.spare_arrow()
        } else {
            KeyEventResult::Ignored
        }
    }
}

pub(crate) struct MenuPanelState;

impl StatefulView for MenuPanel {
    type State = MenuPanelState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        MenuPanelState
    }
}

impl ViewState<MenuPanel> for MenuPanelState {
    fn build(&self, view: &MenuPanel, ctx: &dyn BuildContext) -> impl IntoView {
        let min_target =
            GestureArenaScope::settings_or_default_of(ctx).min_target_for(PointerKind::Touch);
        let platform = PlatformConvention::of(ctx);
        let PanelLook {
            direction,
            style,
            close,
        } = &view.look;
        let marks = view.lines.iter().any(|line| match line.of {
            RowOf::Item(at) => view.items[at].mark().is_some(),
            RowOf::Submenu(_) => false,
        });
        let follows_pointer = view.follows_pointer();
        let choices: Rc<[Choose]> = view
            .items
            .iter()
            .map(|item| {
                Choose(Rc::new({
                    let (item, close) = (Rc::clone(item), Rc::clone(close));
                    // The menu closes before the command runs, so a command
                    // that fails leaves no menu open behind it. A command
                    // that cannot run now leaves the menu as it is.
                    move |ctx: &mut EventContext<'_>| {
                        if item.can_run() {
                            close();
                            let _ = item.perform(ctx);
                        }
                    }
                }))
            })
            .collect();
        let rows = view.lines.iter().enumerate().flat_map(|(place, line)| {
            let separator = line.starts_group.then(|| separator(style.separator));
            let (shows, tail, choose, tap) = match &line.of {
                RowOf::Item(at) => {
                    let item = Rc::clone(&view.items[*at]);
                    let key = item.key().map(|key| key.label(platform).into());
                    let choose = choices[*at].clone();
                    (RowShows::Item(item), key, choose.clone(), choose)
                }
                RowOf::Submenu(opener) => {
                    let open = |enters| {
                        let opener = Rc::clone(opener);
                        Choose(Rc::new(move |_ctx: &mut EventContext<'_>| {
                            opener.open(enters);
                        }))
                    };
                    let arrow = submenus::arrow(*direction).into();
                    let shows = RowShows::Submenu(Rc::clone(opener));
                    (shows, Some(arrow), open(true), open(false))
                }
            };
            let row = MenuRow {
                shows,
                tail,
                marks,
                node: Rc::clone(&line.node),
                direction: *direction,
                min_target,
                style: Rc::clone(style),
                choose,
                tap,
                enters: view.enters && place == 0,
                pointed: follows_pointer.then(|| (Rc::clone(&view.submenus), view.depth)),
            };
            separator.into_iter().chain([row.boxed()])
        });
        let column = Column::new(rows.collect::<Vec<BoxedView>>())
            .main_axis_size(MainAxisSize::Min)
            .cross_axis_alignment(CrossAxisAlignment::Stretch);
        let mut lines = SingleChildScrollView::new()
            .part_of_menu()
            .child(column)
            .boxed();
        if view.has_submenu() {
            let (submenus, depth) = (Rc::clone(&view.submenus), view.depth);
            lines = ScrollListener::new(lines)
                .on_scroll(move |_ctx, scrolled| submenus.scrolled(depth, scrolled.change))
                .boxed();
        }
        let content = Padding::new(style.padding).child(lines);
        let surface = match &style.backdrop {
            Some(_) if OnPopupSurface::of(ctx) => {
                let mut surface = style.surface.clone();
                surface.color = surface.color.map(|color| color.with_alpha(u8::MAX));
                DecoratedBox::new(surface).child(content).boxed()
            }
            Some(filter) => frosted(&style.surface, filter.clone(), content),
            None => DecoratedBox::new(style.surface.clone())
                .child(content)
                .boxed(),
        };
        let sized = match style.width {
            Some(width) => ConstrainedBox::new(BoxConstraints::tight_for(Some(width), None))
                .child(surface)
                .boxed(),
            None => IntrinsicWidth::new().child(surface).boxed(),
        };
        let mut keys = Shortcuts::new(
            Actions::new(sized)
                .action(MoveFocus(view.clone()))
                .action(ChooseByKey(choices)),
        );
        for (key, step) in [
            (NamedKey::ArrowDown, MenuStep::Next),
            (NamedKey::ArrowUp, MenuStep::Previous),
            (NamedKey::Home, MenuStep::First),
            (NamedKey::End, MenuStep::Last),
        ] {
            keys = keys.shortcut(SingleActivator::named(key), step);
        }
        // The keys the items show perform them here too: the menu holds the
        // focus, so they do not reach the page. After the menu's own keys.
        for (index, item) in view.items.iter().enumerate() {
            for key in item.keys() {
                keys = keys.shortcut(key.clone(), ChooseNth(index));
            }
        }
        let panel = view.clone();
        let keys = Focus::new(keys)
            .can_request_focus(false)
            .debug_label("menu keys")
            .on_key_event(move |_ctx, event| panel.key(event));
        let panel = Semantics::new()
            .container(true)
            .role(SemanticsRole::Menu)
            .child(Directionality::new(*direction, keys));
        if !follows_pointer {
            return panel.boxed();
        }
        let (submenus, place, depth) = (Rc::clone(&view.submenus), view.place.clone(), view.depth);
        let followed = MouseRegion::new()
            .on_hover(move |_ctx, _source, at| submenus.moved(&place, depth, at))
            .child(panel);
        AnchoredBox::new(view.place.clone(), followed).boxed()
    }
}

/// `content` on `surface`, over the backdrop `filter` leaves within the surface's
/// corners. The shadow is cast outside the filter, which would cut it off.
fn frosted(surface: &BoxDecoration, filter: ImageFilter, content: impl IntoView) -> BoxedView {
    let mut pane = surface.clone();
    let shadow = pane.box_shadow.take();
    let radius = pane.border_radius;
    let glass = BackdropFilter::new(filter).child(DecoratedBox::new(pane).child(content));
    DecoratedBox::new(
        BoxDecoration::default()
            .set_border_radius(radius)
            .set_box_shadow(shadow),
    )
    .child(
        ClipRRect::new()
            .border_radius(radius.unwrap_or(BorderRadius::ZERO))
            .child(glass),
    )
    .boxed()
}

/// The character `event` types with no modifier that makes a chord of it.
fn typed(event: &KeyEvent) -> Option<&str> {
    let chord = [Modifiers::CONTROL, Modifiers::ALT, Modifiers::META];
    let is_chord = chord.iter().any(|&key| event.modifiers.contains(key));
    match &event.key {
        Key::Character(typed) if matches!(event.state, KeyState::Down(_)) && !is_chord => {
            Some(typed.as_str())
        }
        _ => None,
    }
}

/// The theme-free menu's surface, and its labels' colour: the menu paints
/// both, so an app's text colour, chosen for its own background, cannot
/// make a label vanish on the menu's.
const MENU_SURFACE: Color = Color::WHITE;
const MENU_LABEL: Color = Color::BLACK;
/// On the white surface: 5.7 to 1 for a key, 3 to 1 for an item that cannot
/// run, which must still be read to be known.
const MENU_KEY: Color = Color::rgb(0x66, 0x66, 0x66);
const MENU_DISABLED: Color = Color::rgb(0x94, 0x94, 0x94);
const MENU_SEPARATOR: Color = Color::rgb(0xD9, 0xD9, 0xD9);

/// The room between an item's label and its key.
const KEY_GAP: f64 = 24.0;
/// The room a mark takes before the labels of a menu that has one.
const MARK_WIDTH: f64 = 20.0;

/// The line between two groups of items. It is no item: neither the focus
/// nor assistive technology stops at it.
fn separator(color: Color) -> BoxedView {
    Padding::symmetric(0.0, 4.0)
        .child(
            ConstrainedBox::new(BoxConstraints::tight_for(None, Some(1.0)))
                .child(ColoredBox::new(color)),
        )
        .boxed()
}

/// One item: a focusable row labelled by its command, chosen by a tap, the
/// activation keys or assistive technology's click, and painted in the
/// style's hover colour under a mouse pointer. While its command cannot run
/// it is dimmed and does nothing, and the focus still reaches it, so the
/// keyboard and a screen reader find what is there. The menu is a route of the
/// navigator's overlay, outside the area's subtree, so its label reads in
/// the area's `direction`, not the overlay's.
///
/// A line with a submenu is such a row too: it opens the submenu, says so to
/// assistive technology, and is highlighted while the submenu is open.
#[derive(Clone, StatefulView)]
struct MenuRow {
    shows: RowShows,
    /// What stands at its end: the key that performs the command, as the menu
    /// writes it, or the arrow to a submenu.
    tail: Option<Rc<str>>,
    /// Whether an item of the menu has a mark, so that every label leaves
    /// room for one.
    marks: bool,
    node: Rc<FocusNode>,
    direction: TextDirection,
    min_target: f64,
    style: Rc<MenuStyle>,
    /// What the activation keys do.
    choose: Choose,
    /// What a tap does.
    tap: Choose,
    /// Whether the row takes the focus as it is built.
    enters: bool,
    /// Who is told of the pointer on the row, of the panel at which depth.
    pointed: Option<(Rc<Submenus>, usize)>,
}

#[derive(Clone)]
enum RowShows {
    Item(Rc<ShownItem>),
    Submenu(Rc<Opener>),
}

impl RowShows {
    fn label(&self) -> &str {
        match self {
            Self::Item(item) => item.label(),
            Self::Submenu(opener) => &opener.label,
        }
    }

    fn mark(&self) -> Option<bool> {
        match self {
            Self::Item(item) => item.mark(),
            Self::Submenu(_) => None,
        }
    }

    fn is_enabled(&self) -> bool {
        match self {
            Self::Item(item) => item.enabled.get(),
            Self::Submenu(_) => true,
        }
    }

    fn opener(&self) -> Option<&Rc<Opener>> {
        match self {
            Self::Item(_) => None,
            Self::Submenu(opener) => Some(opener),
        }
    }
}

struct MenuRowState {
    hovered: Signal<bool>,
}

impl StatefulView for MenuRow {
    type State = MenuRowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let row = match &self.shows {
            RowShows::Item(item) => &item.row,
            RowShows::Submenu(opener) => &opener.row,
        };
        drop(row.replace(Some(ctx.rebuild_handle())));
        MenuRowState {
            hovered: ctx.signal(false),
        }
    }
}

impl MenuRow {
    /// The mark, the label and the tail. An item of a menu without marks and
    /// with nothing at its end is its label alone.
    fn content(&self, text: RowText) -> BoxedView {
        let words = |words: &str, direction: TextDirection, style: TextStyle| {
            Text::new(words.to_owned())
                .direction(direction)
                .style(style)
        };
        let label = Align::new(AlignmentDirectional::CENTER_START.resolve(self.direction)).child(
            words(self.shows.label(), self.direction, text.label.clone()),
        );
        if !self.marks && self.tail.is_none() {
            return label.boxed();
        }
        let mut parts: Vec<BoxedView> = Vec::with_capacity(4);
        if self.marks {
            let mark = (self.shows.mark() == Some(true))
                .then(|| words("\u{2713}", TextDirection::Ltr, text.label).boxed());
            let room = ConstrainedBox::new(BoxConstraints::tight_for(Some(MARK_WIDTH), None));
            parts.push(match mark {
                Some(mark) => room.child(Center::new().child(mark)).boxed(),
                None => room.boxed(),
            });
        }
        parts.push(Expanded::new(label).boxed());
        if let Some(tail) = &self.tail {
            parts.push(ConstrainedBox::new(BoxConstraints::tight_for(Some(KEY_GAP), None)).boxed());
            parts.push(words(tail, TextDirection::Ltr, text.key).boxed());
        }
        Row::new(parts).boxed()
    }
}

impl ViewState<MenuRow> for MenuRowState {
    fn build(&self, view: &MenuRow, ctx: &dyn BuildContext) -> impl IntoView {
        let style = &view.style;
        let enabled = view.shows.is_enabled();
        if let Some(opener) = view.shows.opener() {
            drop(opener.scrolls.replace(FocusRevealScope::of(ctx)));
        }
        let is_open = view.shows.opener().is_some_and(|opener| opener.is_open());
        let height = style.item_height.unwrap_or(if view.min_target.is_finite() {
            view.min_target.max(0.0)
        } else {
            0.0
        });
        let height = BoxConstraints::new(0.0, f64::INFINITY, height, f64::INFINITY);
        let lit = style.hover.is_some() && (is_open || (self.hovered.get(ctx) && enabled));
        let label = Padding::new(style.item_padding)
            .child(ExcludeSemantics::new().child(view.content(style.text(enabled, lit))));
        let content = match style.hover {
            Some(color) if lit => ConstrainedBox::new(height)
                .child(
                    DecoratedBox::new(
                        BoxDecoration::with_color(color).set_border_radius(style.item_radius),
                    )
                    .child(label),
                )
                .boxed(),
            _ => ConstrainedBox::new(height).child(label).boxed(),
        };
        let focus = Actions::new(
            Focus::new(FocusRing::new(content))
                .focus_node(Rc::clone(&view.node))
                .autofocus(view.enters)
                .debug_label("menu item"),
        )
        .action::<ActivateIntent>(view.choose.clone())
        .action::<ButtonActivateIntent>(view.choose.clone())
        .action::<ActivationPressIntent>(view.choose.clone());
        let tap = Rc::clone(&view.tap.0);
        let mut row = GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |ctx| tap(ctx))
            .child(focus);
        if view.shows.opener().is_some() {
            row = row.click_said_around();
        }
        let row = if style.hover.is_some() || view.pointed.is_some() {
            let (enter, leave) = (self.hovered, self.hovered);
            let (pointed, left) = (view.pointed.clone(), view.pointed.clone());
            let opener = view.shows.opener().map(Rc::clone);
            MouseRegion::new()
                .on_enter(move |ctx, _source, _at| {
                    let set = enter.set(ctx, true);
                    if let Some((submenus, depth)) = &pointed {
                        submenus.pointed(*depth, opener.as_ref());
                    }
                    set
                })
                .on_exit(move |ctx, _source, _at| {
                    let set = leave.set(ctx, false);
                    if let Some((submenus, ..)) = &left {
                        submenus.left();
                    }
                    set
                })
                .child(row)
                .boxed()
        } else {
            row.boxed()
        };
        let row = match view.shows.opener() {
            Some(opener) => AnchoredBox::new(opener.place.clone(), row).boxed(),
            None => row,
        };
        let mut semantics = Semantics::new().container(true).label(view.shows.label());
        semantics = match view.shows.mark() {
            Some(on) => semantics
                .role(SemanticsRole::MenuItemCheckbox)
                .toggled(Toggled::from_bool(on)),
            None => semantics.role(SemanticsRole::MenuItem),
        };
        match &view.shows {
            RowShows::Submenu(opener) => {
                let (opens, closes, turns) =
                    (Rc::clone(opener), Rc::clone(opener), Rc::clone(opener));
                semantics = semantics
                    .has_popup(HasPopup::Menu)
                    .expandable(
                        is_open,
                        move |_ctx| opens.open(false),
                        move |_ctx| closes.close(),
                    )
                    // The one request of most platforms' readers, for either way.
                    .on_click(move |_ctx| turns.toggle());
            }
            // As `aria-keyshortcuts` writes them, not as the row draws the first.
            RowShows::Item(item) => {
                let keys = SingleActivator::aria_list(item.keys());
                if !keys.is_empty() {
                    semantics = semantics.keyboard_shortcut(keys);
                }
            }
        }
        if !enabled {
            semantics = semantics.enabled(false);
        }
        semantics.child(row)
    }
}

impl fmt::Debug for MenuRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuRow")
            .field("label", &self.shows.label())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for MenuRowState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuRowState").finish_non_exhaustive()
    }
}

/// Chooses one item: closes the menu, then performs the item's command.
#[derive(Clone)]
struct Choose(Rc<dyn Fn(&mut EventContext<'_>)>);

impl Action<ActivateIntent> for Choose {
    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        (self.0)(ctx);
        ActionOutcome::Performed
    }
}

impl Action<ButtonActivateIntent> for Choose {
    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ButtonActivateIntent) -> ActionOutcome {
        (self.0)(ctx);
        ActionOutcome::Performed
    }
}

/// Space's key-down on an item: consumed, so its release chooses it.
impl Action<ActivationPressIntent> for Choose {
    fn invoke(
        &self,
        _ctx: &mut EventContext<'_>,
        _intent: &ActivationPressIntent,
    ) -> ActionOutcome {
        ActionOutcome::Performed
    }
}

/// Chooses the item of this place in the menu.
#[derive(Clone, Copy, Debug)]
struct ChooseNth(usize);

impl Intent for ChooseNth {}

/// Chooses an item of the open menu by its key.
struct ChooseByKey(Rc<[Choose]>);

impl Action<ChooseNth> for ChooseByKey {
    fn invoke(&self, ctx: &mut EventContext<'_>, nth: &ChooseNth) -> ActionOutcome {
        let Some(choose) = self.0.get(nth.0) else {
            return ActionOutcome::NotPerformed;
        };
        (choose.0)(ctx);
        ActionOutcome::Performed
    }
}

/// A move of the focus between a menu's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuStep {
    Next,
    Previous,
    First,
    Last,
}

impl Intent for MenuStep {}

/// Moves the focus between the lines, wrapping at either end. A submenu the
/// pointer opened beside another line closes.
struct MoveFocus(MenuPanel);

impl Action<MenuStep> for MoveFocus {
    fn invoke(&self, _ctx: &mut EventContext<'_>, step: &MenuStep) -> ActionOutcome {
        let lines = &self.0.lines;
        let count = lines.len();
        if count == 0 {
            return ActionOutcome::NotPerformed;
        }
        let focused = lines.iter().position(|line| line.node.has_focus());
        let target = match (step, focused) {
            (MenuStep::First, _) | (MenuStep::Next, None) => 0,
            (MenuStep::Last, _) | (MenuStep::Previous, None) => count - 1,
            (MenuStep::Next, Some(index)) => (index + 1) % count,
            (MenuStep::Previous, Some(index)) => (index + count - 1) % count,
        };
        self.0.submenus.close_from(self.0.depth);
        let _ = lines[target].node.request_focus();
        ActionOutcome::Performed
    }
}

impl fmt::Debug for MenuPanel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuPanel")
            .field("items", &self.items)
            .field("depth", &self.depth)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for MenuPanelState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MenuPanelState")
    }
}

// ============================================================================
// The plain selection menu
// ============================================================================

/// The theme-free [`SelectionMenu`] [`WidgetsApp`](crate::WidgetsApp)
/// installs: the popup is this module's plain menu, and the toolbar a white
/// strip of the same labels in a row, the ones it has no room for behind
/// "⋯" ([`ToolbarItems`]).
///
/// The toolbar's buttons never take the focus, so the field keeps it and its
/// input session; each is a button to assistive technology, labelled by its
/// command.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlainSelectionMenu;

impl SelectionMenu for PlainSelectionMenu {
    fn toolbar(
        &self,
        items: &[MenuItem],
        _placement: &ToolbarPlacementWatch,
        ctx: &dyn BuildContext,
    ) -> BoxedView {
        let min_target =
            GestureArenaScope::settings_or_default_of(ctx).min_target_for(PointerKind::Touch);
        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        let buttons: Vec<BoxedView> = items
            .iter()
            .map(|item| {
                let chosen = item.clone();
                toolbar_button(
                    item.label().to_owned(),
                    item.label().to_owned(),
                    move |ctx| {
                        let _ = chosen.perform(ctx);
                    },
                    direction,
                    min_target,
                )
            })
            .collect();
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Toolbar)
            .child(ColoredBox::new(MENU_SURFACE).child(
                // The commands the room has no space for are behind "⋯".
                ToolbarItems::new(buttons).overflow_button(move |controller, ctx| {
                    let strings = BoxedWidgetsLocalizations::of(ctx);
                    let (glyph, label) = if controller.is_expanded() {
                        ("\u{2039}", strings.back_button_label())
                    } else {
                        ("\u{22EF}", strings.more_button_label())
                    };
                    let controller = controller.clone();
                    toolbar_button(
                        glyph.to_owned(),
                        label.to_owned(),
                        move |_ctx| controller.toggle(),
                        direction,
                        min_target,
                    )
                }),
            ))
            .boxed()
    }

    fn popup(&self) -> Rc<dyn SelectionPopup> {
        Rc::new(MenuPopup::new())
    }
}

/// One toolbar button: `text` shown, `label` heard, `tap` run on a tap.
#[track_caller]
fn toolbar_button(
    text: String,
    label: String,
    tap: impl Fn(&mut EventContext<'_>) + 'static,
    direction: TextDirection,
    min_target: f64,
) -> BoxedView {
    let side = if min_target.is_finite() {
        min_target.max(0.0)
    } else {
        0.0
    };
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label(label)
        .child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |ctx| tap(ctx))
                .child(
                    ConstrainedBox::new(BoxConstraints::new(
                        side,
                        f64::INFINITY,
                        side,
                        f64::INFINITY,
                    ))
                    .child(
                        Padding::symmetric(12.0, 8.0).child(
                            Align::new(AlignmentDirectional::CENTER.resolve(direction))
                                .width_factor(1.0)
                                .height_factor(1.0)
                                .child(
                                    ExcludeSemantics::new().child(
                                        Text::new(text)
                                            .direction(direction)
                                            .style(TextStyle::default().with_color(MENU_LABEL)),
                                    ),
                                ),
                        ),
                    ),
                ),
        )
        .boxed()
}

/// The [`SelectionPopup`] every look can use: the popup menu of this crate, for
/// one mounted field or area. By itself it is the theme-free one of
/// [`PlainSelectionMenu`]; a look that draws its own passes its style to
/// [`styled_presenter`](Self::styled_presenter).
#[derive(Default)]
pub struct MenuPopup {
    session: Rc<MenuSession>,
}

impl MenuPopup {
    /// A popup with no menu open.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// [`presenter`](SelectionPopup::presenter) of a menu that looks like
    /// `style`. It is called in each build of the field or area, so a look keeps
    /// its style while the theme it was made from stands.
    #[must_use]
    pub fn styled_presenter(
        &self,
        ctx: &dyn BuildContext,
        origin: &PopupOrigin,
        style: Rc<MenuStyle>,
    ) -> MenuPresenter {
        self.present_as(ctx, origin, Some(style))
    }

    fn present_as(
        &self,
        ctx: &dyn BuildContext,
        origin: &PopupOrigin,
        style: Option<Rc<MenuStyle>>,
    ) -> MenuPresenter {
        let presenter = Presenter {
            session: Rc::clone(&self.session),
            navigator: NavigatorHandle::maybe_of(ctx),
            anchor: origin.anchor().clone(),
            owner: origin.owner().cloned(),
            direction: Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr),
            style,
            offset: Offset::ZERO,
            name: "ContextMenuArea",
        };
        MenuPresenter::new(move |_ctx, request| presenter.present(request))
    }
}

impl fmt::Debug for MenuPopup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuPopup")
            .field("open", &self.session.is_open())
            .finish()
    }
}

impl SelectionPopup for MenuPopup {
    fn presenter(&self, ctx: &dyn BuildContext, origin: &PopupOrigin) -> MenuPresenter {
        self.present_as(ctx, origin, None)
    }

    fn close(&self) {
        self.session.close_current();
    }
}

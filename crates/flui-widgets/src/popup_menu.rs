//! The plain popup menu: shows a [`MenuRequest`] as a popup route on the
//! nearest navigator, placed at the pointer that opened
//! it or below its anchor, with a focus trap, the focus restored on close,
//! Escape and a tap outside as dismissal (and, where the screen reader dismisses
//! through the barrier, its button named by the localized "Dismiss menu"), and
//! the page below hidden from assistive technology while it is open.
//! [`ContextMenuArea`](crate::ContextMenuArea) presents its menu through it.
//!
//! The menu is plain: a white panel of rows, one per command, each labelled
//! by its command. The design packages style it.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{MainAxisSize, SubtreeAnchor};
use flui_painting::AlignmentDirectional;
use flui_painting::styling::Color;
use flui_painting::typography::TextStyle;
use flui_platform::input::keyboard::NamedKey;
use flui_platform::input::pointer::PointerKind;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::SingleChildLayoutDelegate;
use flui_rendering::pipeline::PipelineCell;
use flui_view::BoxedView;
use flui_view::prelude::*;

use crate::interaction::{
    Action, ActionOutcome, Actions, ActivateIntent, ActivationPressIntent, ButtonActivateIntent,
    Focus, FocusRing, GestureDetector, Intent, MenuItem, MenuPresenter, MenuRequest, Shortcuts,
    SingleActivator,
};
use crate::localization::{
    BoxedWidgetsLocalizations, DefaultWidgetsLocalizations, Directionality, WidgetsLocalizations,
};
use crate::navigator::{NavigatorHandle, PopupRoute, RouteId};
use crate::{
    Align, ColoredBox, Column, ConstrainedBox, CustomSingleChildLayout, ExcludeSemantics,
    IntrinsicWidth, Padding, PopupOrigin, SelectionMenu, SelectionPopup, Semantics, Text,
    ToolbarItems,
};
use flui_semantics::SemanticsRole;
use flui_view::environment::GestureArenaScope;

// ============================================================================
// Opening and closing
// ============================================================================

/// The menu an area has open, shared by the area and the menu's page.
#[derive(Default)]
pub(crate) struct MenuSession {
    open: RefCell<Option<Rc<OpenMenu>>>,
}

/// One shown menu: the navigator it is a route of, and that route.
struct OpenMenu {
    navigator: NavigatorHandle,
    route: Cell<Option<RouteId>>,
}

impl MenuSession {
    pub(crate) fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }

    fn is_current(&self, menu: &Rc<OpenMenu>) -> bool {
        self.open
            .borrow()
            .as_ref()
            .is_some_and(|open| Rc::ptr_eq(open, menu))
    }

    /// Close whatever menu is open, removing its route.
    pub(crate) fn close_current(&self) {
        let open = self.open.take();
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
            let outgoing = self.open.take();
            drop(outgoing);
        }
    }
}

/// Shows an area's menu requests.
pub(crate) struct Presenter {
    pub(crate) session: Rc<MenuSession>,
    pub(crate) navigator: Option<NavigatorHandle>,
    pub(crate) anchor: SubtreeAnchor,
    pub(crate) owner: Option<PipelineCell>,
    pub(crate) direction: TextDirection,
    /// What assistive technology calls the barrier behind the menu.
    pub(crate) dismiss_label: &'static str,
}

/// The localized name of the barrier behind a menu shown from `ctx`: Flutter
/// 3.50.1's `showMenu` labels its route's barrier
/// `MaterialLocalizations.menuDismissLabel`.
pub(crate) fn menu_dismiss_label(ctx: &dyn BuildContext) -> &'static str {
    BoxedWidgetsLocalizations::maybe_of(ctx).map_or_else(
        || DefaultWidgetsLocalizations.menu_dismiss_label(),
        |localizations| localizations.menu_dismiss_label(),
    )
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
        let placement = MenuPlacement {
            anchor: self.anchor_in_overlay(&navigator, request.position()),
            direction: self.direction,
        };
        let menu = Rc::new(OpenMenu {
            navigator: navigator.clone(),
            route: Cell::new(None),
        });
        let outgoing = self.session.open.replace(Some(Rc::clone(&menu)));
        drop(outgoing);
        let panel = MenuPanel {
            items: request.items().into(),
            placement,
            session: Rc::clone(&self.session),
            menu: Rc::clone(&menu),
        };
        let route =
            PopupRoute::<()>::new(move |_ctx, _animation, _secondary| panel.clone().boxed())
                .barrier_dismissible(true)
                .barrier_label(self.dismiss_label)
                .transition_duration(Duration::ZERO)
                .reverse_transition_duration(Duration::ZERO)
                .named("ContextMenuArea");
        match navigator.push_identified(route) {
            Some(route) => menu.route.set(Some(route)),
            None => self.session.closed(&menu),
        }
    }

    /// Where the menu hangs from, in the navigator overlay's space: the
    /// pointer that opened it, or else the area's bounds.
    fn anchor_in_overlay(&self, navigator: &NavigatorHandle, pointer: Option<Offset<f64>>) -> Rect {
        let overlay = navigator.overlay().render_id();
        let owner = self.owner.as_ref();
        let in_root = match pointer {
            Some(at) => Some(Rect::from_ltwh(at.dx, at.dy, 0.0, 0.0)),
            None => owner.and_then(|owner| {
                let area = self.anchor.get()?;
                owner
                    .try_with_layout(|owner| {
                        let size = owner.box_size(area)?;
                        let root = owner.root_id()?;
                        let transform = owner.transform_to(area, root)?;
                        Some(transform.transform_rect(&Rect::from_ltwh(
                            0.0,
                            0.0,
                            size.width,
                            size.height,
                        )))
                    })
                    .flatten()
            }),
        };
        let Some(in_root) = in_root else {
            return Rect::from_ltwh(0.0, 0.0, 0.0, 0.0);
        };
        let in_overlay = owner.zip(overlay).and_then(|(owner, overlay)| {
            owner
                .try_with_layout(|owner| {
                    let corner =
                        |x: f64, y: f64| owner.global_to_local(overlay, Point::new(x, y), None);
                    let top_left = corner(in_root.left(), in_root.top())?;
                    let bottom_right = corner(in_root.right(), in_root.bottom())?;
                    Some(Rect::from_points(top_left, bottom_right))
                })
                .flatten()
        });
        in_overlay.unwrap_or(in_root)
    }
}

// ============================================================================
// The menu
// ============================================================================

/// Where the menu goes inside the overlay: hanging from `anchor` towards the
/// reading direction's trailing side and down, flipped across the anchor on
/// an axis without room, then kept inside the overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MenuPlacement {
    anchor: Rect,
    direction: TextDirection,
}

impl MenuPlacement {
    fn position(&self, size: Size, menu: Size) -> Offset<f64> {
        let (anchor, width, height) = (self.anchor, menu.width, menu.height);
        let x = match self.direction {
            TextDirection::Ltr if anchor.left() + width <= size.width => anchor.left(),
            TextDirection::Ltr => anchor.right() - width,
            TextDirection::Rtl if anchor.right() - width >= 0.0 => anchor.right() - width,
            TextDirection::Rtl => anchor.left(),
        };
        let y = if anchor.bottom() + height <= size.height {
            anchor.bottom()
        } else {
            anchor.top() - height
        };
        let inside = |at: f64, extent: f64, room: f64| {
            let at = at.min(room - extent).max(0.0);
            if at.is_finite() { at } else { 0.0 }
        };
        Offset::new(inside(x, width, size.width), inside(y, height, size.height))
    }
}

impl SingleChildLayoutDelegate for MenuPlacement {
    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        constraints.loosen()
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset {
        self.position(size, child_size)
    }

    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// The menu's page: the panel of items, placed.
#[derive(Clone, StatefulView)]
struct MenuPanel {
    items: Rc<[MenuItem]>,
    placement: MenuPlacement,
    session: Rc<MenuSession>,
    menu: Rc<OpenMenu>,
}

struct MenuPanelState {
    nodes: Rc<[Rc<FocusNode>]>,
    session: Rc<MenuSession>,
    menu: Rc<OpenMenu>,
}

impl StatefulView for MenuPanel {
    type State = MenuPanelState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        MenuPanelState {
            nodes: self
                .items
                .iter()
                .map(|_| FocusNode::with_debug_label("ContextMenuArea item"))
                .collect(),
            session: Rc::clone(&self.session),
            menu: Rc::clone(&self.menu),
        }
    }
}

impl ViewState<MenuPanel> for MenuPanelState {
    /// The page goes when its route does, however it was closed.
    fn dispose(&mut self) {
        self.session.closed(&self.menu);
    }

    fn build(&self, view: &MenuPanel, ctx: &dyn BuildContext) -> impl IntoView {
        let min_target =
            GestureArenaScope::settings_or_default_of(ctx).min_target_for(PointerKind::Touch);
        let direction = view.placement.direction;
        let rows: Vec<BoxedView> = view
            .items
            .iter()
            .zip(self.nodes.iter())
            .map(|(item, node)| {
                let choose = Choose(Rc::new({
                    let (item, session, menu) = (
                        item.clone(),
                        Rc::clone(&view.session),
                        Rc::clone(&view.menu),
                    );
                    // The menu closes before the command runs, so a command
                    // that fails leaves no menu open behind it.
                    move |ctx: &mut EventContext<'_>| {
                        session.close(&menu);
                        let _ = item.perform(ctx);
                    }
                }));
                menu_row(item.label(), Rc::clone(node), direction, min_target, choose)
            })
            .collect();
        let mut keys = Shortcuts::new(
            Actions::new(
                ColoredBox::new(MENU_SURFACE).child(
                    Padding::symmetric(0.0, 4.0).child(
                        IntrinsicWidth::new()
                            .child(Column::new(rows).main_axis_size(MainAxisSize::Min)),
                    ),
                ),
            )
            .action(MoveFocus(Rc::clone(&self.nodes))),
        );
        for (key, step) in [
            (NamedKey::ArrowDown, MenuStep::Next),
            (NamedKey::ArrowUp, MenuStep::Previous),
            (NamedKey::Home, MenuStep::First),
            (NamedKey::End, MenuStep::Last),
        ] {
            keys = keys.shortcut(SingleActivator::named(key), step);
        }
        CustomSingleChildLayout::new(view.placement).child(
            Semantics::new()
                .container(true)
                .role(SemanticsRole::Menu)
                .child(keys),
        )
    }
}

/// The theme-free menu's surface, and its labels' colour: the menu paints
/// both, so an app's text colour, chosen for its own background, cannot
/// make a label vanish on the menu's.
const MENU_SURFACE: Color = Color::WHITE;
const MENU_LABEL: Color = Color::BLACK;

/// One item: a focusable row labelled by its command, chosen by a tap, the
/// activation keys or assistive technology's click. The menu is a route of
/// the navigator's overlay, outside the area's subtree, so its label reads in
/// the area's `direction`, not the overlay's.
fn menu_row(
    label: &str,
    node: Rc<FocusNode>,
    direction: TextDirection,
    min_target: f64,
    choose: Choose,
) -> BoxedView {
    let side = if min_target.is_finite() {
        min_target.max(0.0)
    } else {
        0.0
    };
    let content = ConstrainedBox::new(BoxConstraints::new(0.0, f64::INFINITY, side, f64::INFINITY))
        .child(
            Padding::symmetric(12.0, 8.0).child(
                Align::new(AlignmentDirectional::CENTER_START.resolve(direction)).child(
                    ExcludeSemantics::new().child(
                        Text::new(label.to_owned())
                        .direction(direction)
                        // Only the colour: the app's type still reaches the label.
                        .style(TextStyle::default().with_color(MENU_LABEL)),
                    ),
                ),
            ),
        );
    let focus = Actions::new(
        Focus::new(FocusRing::new(content))
            .focus_node(node)
            .debug_label("ContextMenuArea item"),
    )
    .action::<ActivateIntent>(choose.clone())
    .action::<ButtonActivateIntent>(choose.clone())
    .action::<ActivationPressIntent>(choose.clone());
    let tap = choose.0;
    Semantics::new()
        .container(true)
        .role(SemanticsRole::MenuItem)
        .label(label)
        .child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |ctx| tap(ctx))
                .child(focus),
        )
        .boxed()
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

/// A move of the focus between a menu's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuStep {
    Next,
    Previous,
    First,
    Last,
}

impl Intent for MenuStep {}

/// Moves the focus between the items, wrapping at either end.
struct MoveFocus(Rc<[Rc<FocusNode>]>);

impl Action<MenuStep> for MoveFocus {
    fn invoke(&self, _ctx: &mut EventContext<'_>, step: &MenuStep) -> ActionOutcome {
        let count = self.0.len();
        if count == 0 {
            return ActionOutcome::NotPerformed;
        }
        let focused = self.0.iter().position(|node| node.has_focus());
        let target = match (step, focused) {
            (MenuStep::First, _) | (MenuStep::Next, None) => 0,
            (MenuStep::Last, _) | (MenuStep::Previous, None) => count - 1,
            (MenuStep::Next, Some(index)) => (index + 1) % count,
            (MenuStep::Previous, Some(index)) => (index + count - 1) % count,
        };
        let _ = self.0[target].request_focus();
        ActionOutcome::Performed
    }
}

impl fmt::Debug for MenuPanel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuPanel")
            .field("items", &self.items)
            .field("placement", &self.placement)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for MenuPanelState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuPanelState")
            .field("items", &self.nodes.len())
            .finish_non_exhaustive()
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
    fn toolbar(&self, items: &[MenuItem], ctx: &dyn BuildContext) -> BoxedView {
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
        Rc::new(PlainPopup {
            session: Rc::new(MenuSession::default()),
        })
    }
}

/// One toolbar button: `text` shown, `label` heard, `tap` run on a tap.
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

/// The plain popup of one field or area: the menu it has open.
struct PlainPopup {
    session: Rc<MenuSession>,
}

impl SelectionPopup for PlainPopup {
    fn presenter(&self, ctx: &dyn BuildContext, origin: &PopupOrigin) -> MenuPresenter {
        let presenter = Presenter {
            session: Rc::clone(&self.session),
            navigator: NavigatorHandle::maybe_of(ctx),
            anchor: origin.anchor().clone(),
            owner: origin.owner().cloned(),
            direction: Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr),
            dismiss_label: menu_dismiss_label(ctx),
        };
        Rc::new(move |_ctx, request| presenter.present(request))
    }

    fn close(&self) {
        self.session.close_current();
    }
}

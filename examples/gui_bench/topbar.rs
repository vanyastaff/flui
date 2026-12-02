//! The top bar: the page title, the search input, the live switch with its spinner and its
//! timer, the export button and the avatar; and the export menu over the content.

use std::rc::Rc;
use std::time::Duration;

use flui::animation::{Animation, AnimationController, DrivenController, RepeatMode};
use flui::interaction::FocusNode;
use flui::painting::styling::BoxDecoration;
use flui::prelude::*;
use flui::view::environment::VsyncScope;
use flui::widgets::RotationTransition;

use crate::spec;
use crate::style::{self, REGULAR, SEMIBOLD, WHITE, avatar, color, filled, text};
use crate::{AppData, AppSignals};

/// The bar under the window's top edge.
#[derive(Clone, StatelessView)]
pub struct Topbar {
    pub signals: AppSignals,
    pub data: Rc<AppData>,
}

/// Places `child` at `x` (window coordinates) and `y` inside the bar.
fn at(x: f32, y: f32, child: impl IntoView) -> Positioned {
    Positioned::new(child)
        .left(f64::from(x - spec::SIDEBAR_WIDTH))
        .top(f64::from(y))
}

impl StatelessView for Topbar {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let s = self.signals;
        let height = f64::from(spec::TOPBAR_HEIGHT);
        Container::new()
            .height(height)
            .color(color(spec::TOPBAR_BG))
            .child(Stack::new((
                Positioned::new(SizedBox::height(1.0).child(ColoredBox::new(color(spec::RULE))))
                    .left(0.0)
                    .right(0.0)
                    .bottom(0.0),
                Positioned::new(Align::new(Alignment::CENTER_LEFT).child(Title { nav: s.nav }))
                    .left(f64::from(spec::TOPBAR_TITLE_X - spec::SIDEBAR_WIDTH))
                    .top(0.0)
                    .bottom(1.0),
                at(
                    spec::SEARCH_X,
                    14.0,
                    SearchField {
                        search: s.search,
                        controller: self.data.search_field.clone(),
                    },
                ),
                at(spec::LIVE_X, spec::LIVE_Y, Switch { on: s.live }),
                at(
                    spec::SPINNER_X,
                    32.0 - spec::SPINNER_SIZE / 2.0,
                    LiveParts {
                        live: s.live,
                        tick: s.tick,
                    },
                ),
                at(spec::EXPORT_X, 14.0, export_button(s.menu)),
                at(
                    spec::TOPBAR_AVATAR_X,
                    14.0,
                    avatar(spec::USER_INITIALS, 36.0, 13.0, spec::USER_COLOR),
                ),
            )))
    }
}

/// The page title: the label of the active nav item.
#[derive(Clone, StatelessView)]
struct Title {
    nav: Signal<usize>,
}

impl StatelessView for Title {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        text(
            spec::NAV_ITEMS[self.nav.get(ctx)],
            f64::from(spec::TITLE_FONT + 4.0),
            spec::TEXT,
            SEMIBOLD,
        )
    }
}

/// The search input: FLUI's single-line `EditableText` in a box of the spec, with the
/// placeholder over it while it is empty. (`RawTextField` paints a fixed white box with a gray
/// border of its own, which the spec's input does not have.)
#[derive(Clone, StatefulView)]
struct SearchField {
    search: Signal<String>,
    controller: TextEditingController,
}

struct SearchFieldState {
    focus: Rc<FocusNode>,
}

impl StatefulView for SearchField {
    type State = SearchFieldState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> SearchFieldState {
        SearchFieldState {
            focus: FocusNode::new(),
        }
    }
}

impl ViewState<SearchField> for SearchFieldState {
    fn build(&self, view: &SearchField, ctx: &dyn BuildContext) -> impl IntoView {
        let search = view.search;
        let empty = search.get(ctx).is_empty();
        let field = EditableText::new(view.controller.clone(), Rc::clone(&self.focus))
            .placeholder(spec::SEARCH_PLACEHOLDER)
            .text_style(
                flui::painting::typography::TextStyle::new()
                    .with_font_size(14.0)
                    .with_color(color(spec::TEXT)),
            )
            .on_changed(move |ctx, value| search.set(ctx, value.to_owned()));
        let mut layers: Vec<BoxedView> = vec![
            Positioned::fill(
                Padding::new(EdgeInsets::symmetric(0.0, 12.0))
                    .child(Align::new(Alignment::CENTER_LEFT).child(field)),
            )
            .boxed(),
        ];
        if empty {
            layers.push(
                Positioned::fill(IgnorePointer::new().child(
                    Padding::new(EdgeInsets::symmetric(0.0, 12.0)).child(
                        Align::new(Alignment::CENTER_LEFT).child(text(
                            spec::SEARCH_PLACEHOLDER,
                            14.0,
                            spec::MUTED,
                            REGULAR,
                        )),
                    ),
                ))
                .boxed(),
            );
        }
        Container::new()
            .width(f64::from(spec::SEARCH_WIDTH))
            .height(f64::from(spec::CONTROL_HEIGHT))
            .decoration(
                filled(spec::INPUT_BG, 8.0).set_border(Some(style::border(spec::INPUT_BORDER))),
            )
            .child(Stack::new(layers))
    }
}

/// A switch of the spec, 40x22: a track and an 18 px knob. `flui-widgets` has none outside the
/// Material catalog, so it is a box under a tap gesture.
#[derive(Clone, StatelessView)]
pub struct Switch {
    pub on: Signal<bool>,
}

impl StatelessView for Switch {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let on = self.on;
        let value = on.get(ctx);
        let track = if value {
            spec::PRIMARY
        } else {
            spec::SWITCH_OFF
        };
        let knob = Container::new().width(18.0).height(18.0).decoration(
            filled(WHITE, 9.0).set_box_shadow(Some(vec![style::shadow(spec::SHADOW_SMALL)])),
        );
        GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |ctx| on.update(ctx, |v| *v = !*v))
            .child(
                Container::new()
                    .width(f64::from(spec::SWITCH_WIDTH))
                    .height(f64::from(spec::SWITCH_HEIGHT))
                    .padding(EdgeInsets::all(2.0))
                    .alignment(if value {
                        Alignment::CENTER_RIGHT
                    } else {
                        Alignment::CENTER_LEFT
                    })
                    .decoration(filled(track, f64::from(spec::SWITCH_HEIGHT) / 2.0))
                    .child(knob),
            )
    }
}

/// While live is on: the spinner and the timer that ticks the metric values.
#[derive(Clone, StatelessView)]
struct LiveParts {
    live: Signal<bool>,
    tick: Signal<u64>,
}

impl StatelessView for LiveParts {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let size = f64::from(spec::SPINNER_SIZE);
        if self.live.get(ctx) {
            SizedBox::new(size, size)
                .child(Stack::new((Spinner, LiveTimer { tick: self.tick })))
                .boxed()
        } else {
            SizedBox::new(size, size).boxed()
        }
    }
}

/// The turning square: a repeating animation controller under a `RotationTransition`.
#[derive(Clone, StatefulView)]
struct Spinner;

struct SpinnerState {
    controller: DrivenController,
}

impl StatefulView for Spinner {
    type State = SpinnerState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> SpinnerState {
        SpinnerState {
            controller: AnimationController::builder(Duration::from_millis(
                spec::SPINNER_PERIOD_MS,
            ))
            .debug_label("gui-bench spinner")
            .build_on(None),
        }
    }
}

impl ViewState<Spinner> for SpinnerState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let _ = self.controller.rebind(VsyncScope::maybe_of(ctx).as_ref());
        if !self.controller.controller().is_animating() {
            let _ = self.controller.controller().repeat(RepeatMode::Restart);
        }
    }

    fn build(&self, _view: &Spinner, _ctx: &dyn BuildContext) -> impl IntoView {
        let size = f64::from(spec::SPINNER_SIZE);
        RotationTransition::new(Rc::new(self.controller.controller().clone())).child(style::sized(
            size,
            size,
            filled(spec::PRIMARY, f64::from(spec::SPINNER_RADIUS)),
        ))
    }
}

/// The timer of the live values: a task on the UI runtime's driver that sleeps
/// `LIVE_INTERVAL_MS` and bumps the tick, cancelled when the view leaves the tree.
#[derive(Clone, StatefulView)]
struct LiveTimer {
    tick: Signal<u64>,
}

struct LiveTimerState {
    _task: Option<flui::scheduler::TaskToken>,
}

impl StatefulView for LiveTimer {
    type State = LiveTimerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> LiveTimerState {
        let tick = self.tick;
        let writer = ctx.writer_source();
        let task = ctx.async_driver().zip(ctx.timer()).map(|(driver, timer)| {
            driver.spawn_local(Box::pin(async move {
                loop {
                    timer
                        .sleep(Duration::from_millis(spec::LIVE_INTERVAL_MS))
                        .await;
                    writer.write(|ctx| {
                        let _ = tick.update(ctx, |t| *t += 1);
                    });
                }
            }))
        });
        LiveTimerState { _task: task }
    }
}

impl ViewState<LiveTimer> for LiveTimerState {
    fn build(&self, _view: &LiveTimer, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::shrink()
    }
}

/// The export button: a primary button that opens and closes the menu.
fn export_button(menu: Signal<bool>) -> impl IntoView {
    GestureDetector::new()
        .behavior(HitTestBehavior::Opaque)
        .on_tap(move |ctx| menu.update(ctx, |open| *open = !*open))
        .child(primary_button(
            spec::EXPORT_LABEL,
            f64::from(spec::EXPORT_WIDTH),
        ))
}

/// A primary button of the spec: `PRIMARY`, radius 8, the small shadow, white semibold text.
pub fn primary_button(label: &str, width: f64) -> Container {
    Container::new()
        .width(width)
        .height(f64::from(spec::CONTROL_HEIGHT))
        .alignment(Alignment::CENTER)
        .decoration(
            filled(spec::PRIMARY, 8.0)
                .set_box_shadow(Some(vec![style::shadow(spec::SHADOW_SMALL)])),
        )
        .child(text(label, 14.0, spec::PRIMARY_TEXT, SEMIBOLD))
}

/// The export menu over the content while it is open. `flui-widgets` has no menu of this look
/// outside the Material catalog, so it is a positioned box in the window's stack.
#[derive(Clone, StatelessView)]
pub struct MenuLayer {
    pub signals: AppSignals,
}

impl StatelessView for MenuLayer {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let menu = self.signals.menu;
        if !menu.get(ctx) {
            return Positioned::new(SizedBox::shrink())
                .left(0.0)
                .top(0.0)
                .boxed();
        }
        let mut items: Vec<BoxedView> = Vec::with_capacity(spec::MENU_ITEMS.len());
        for label in spec::MENU_ITEMS {
            items.push(MenuItemView { label, menu }.boxed());
        }
        Positioned::new(
            Container::new()
                .width(f64::from(spec::MENU_WIDTH))
                .padding(EdgeInsets::all(f64::from(spec::MENU_PADDING)))
                .decoration(
                    filled(spec::CARD_BG, 8.0)
                        .set_border(Some(style::border(spec::RULE)))
                        .set_box_shadow(Some(vec![style::shadow(spec::SHADOW_CARD)])),
                )
                .child(Column::new(items).cross_axis_alignment(CrossAxisAlignment::Stretch)),
        )
        .left(f64::from(spec::MENU_X))
        .top(f64::from(spec::MENU_Y))
        .boxed()
    }
}

/// One item of the menu, which hovers and closes the menu on a click.
#[derive(Clone, StatefulView)]
struct MenuItemView {
    label: &'static str,
    menu: Signal<bool>,
}

struct MenuItemState {
    hovered: Signal<bool>,
}

impl StatefulView for MenuItemView {
    type State = MenuItemState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> MenuItemState {
        MenuItemState {
            hovered: ctx.signal(false),
        }
    }
}

impl ViewState<MenuItemView> for MenuItemState {
    fn build(&self, view: &MenuItemView, ctx: &dyn BuildContext) -> impl IntoView {
        let (hovered, menu) = (self.hovered, view.menu);
        let decoration = if hovered.get(ctx) {
            filled(spec::MENU_HOVER, 6.0)
        } else {
            BoxDecoration::new()
        };
        MouseRegion::new()
            .on_enter(move |ctx, _, _| hovered.set(ctx, true))
            .on_exit(move |ctx, _, _| hovered.set(ctx, false))
            .child(
                GestureDetector::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_tap(move |ctx| menu.set(ctx, false))
                    .child(
                        Container::new()
                            .height(f64::from(spec::MENU_ITEM_HEIGHT))
                            .padding(EdgeInsets::only_left(12.0))
                            .alignment(Alignment::CENTER_LEFT)
                            .decoration(decoration)
                            .child(text(view.label, 14.0, spec::TEXT, REGULAR)),
                    ),
            )
    }
}

//! The sidebar: the brand, the nine nav items and the user at the bottom.

use flui::prelude::*;

use crate::spec;
use crate::style::{BOLD, REGULAR, WHITE, avatar, color, filled, pill, sized, text};

/// The dark sidebar of the app.
#[derive(Clone, PartialEq, StatelessView)]
pub struct Sidebar {
    pub nav: Signal<usize>,
}

impl StatelessView for Sidebar {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut items: Vec<BoxedView> = Vec::with_capacity(spec::NAV_ITEMS.len() + 2);
        let brand = Padding::new(EdgeInsets::new(18.0, 0.0, 0.0, 20.0)).child(
            SizedBox::height(28.0).child(Row::new((
                sized(
                    f64::from(spec::LOGO_SIZE),
                    f64::from(spec::LOGO_SIZE),
                    filled(spec::LOGO, f64::from(spec::LOGO_RADIUS)),
                ),
                SizedBox::width(12.0),
                text(spec::APP_NAME, f64::from(spec::TITLE_FONT), WHITE, BOLD),
            ))),
        );
        items.push(
            SizedBox::height(f64::from(spec::NAV_TOP))
                .child(Align::new(Alignment::TOP_LEFT).child(brand))
                .boxed(),
        );
        for i in 0..spec::NAV_ITEMS.len() {
            if i > 0 {
                items
                    .push(SizedBox::height(f64::from(spec::NAV_STRIDE - spec::NAV_HEIGHT)).boxed());
            }
            items.push(
                Padding::new(EdgeInsets::symmetric(0.0, f64::from(spec::NAV_X)))
                    .child(NavItem {
                        index: i,
                        nav: self.nav,
                    })
                    .boxed(),
            );
        }
        let used = spec::NAV_TOP + spec::NAV_ITEMS.len() as f32 * spec::NAV_STRIDE - 4.0;
        items.push(SizedBox::height(f64::from(spec::USER_RULE_Y - used)).boxed());
        items.push(user().boxed());
        Container::new()
            .width(f64::from(spec::SIDEBAR_WIDTH))
            .color(color(spec::SIDEBAR_BG))
            .child(Column::new(items).cross_axis_alignment(CrossAxisAlignment::Stretch))
    }
}

/// The user block: a rule, the avatar, the name and the role.
fn user() -> BoxedView {
    Column::new((
        SizedBox::height(1.0).child(ColoredBox::new(color(spec::SIDEBAR_RULE))),
        Padding::new(EdgeInsets::new(19.0, 0.0, 0.0, 20.0)).child(Row::new((
            avatar(
                spec::USER_INITIALS,
                f64::from(spec::USER_AVATAR),
                12.0,
                spec::USER_COLOR,
            ),
            SizedBox::width(12.0),
            Column::new((
                text(spec::USER_NAME, 14.0, WHITE, REGULAR),
                text(spec::USER_ROLE, 12.0, spec::SIDEBAR_MUTED, REGULAR),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start),
        ))),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Stretch)
    .boxed()
}

/// One nav item: its own hover state, the active look from the nav signal, and a click that
/// makes it active.
#[derive(Clone, PartialEq, StatefulView)]
pub struct NavItem {
    index: usize,
    nav: Signal<usize>,
}

pub struct NavItemState {
    hovered: Signal<bool>,
}

impl StatefulView for NavItem {
    type State = NavItemState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> NavItemState {
        NavItemState {
            hovered: ctx.signal(false),
        }
    }
}

impl ViewState<NavItem> for NavItemState {
    fn build(&self, view: &NavItem, ctx: &dyn BuildContext) -> impl IntoView {
        let (index, nav, hovered) = (view.index, view.nav, self.hovered);
        let active = nav.get(ctx) == index;
        let background = if active {
            Some(spec::NAV_ACTIVE)
        } else if hovered.get(ctx) {
            Some(spec::NAV_HOVER)
        } else {
            None
        };
        let decoration = match background {
            Some(rgb) => filled(rgb, f64::from(spec::NAV_RADIUS)),
            None => flui::painting::styling::BoxDecoration::new(),
        };
        let icon = if active {
            spec::NAV_ICON_ACTIVE
        } else {
            spec::NAV_ICON_COLOR
        };
        let label = if active { WHITE } else { spec::SIDEBAR_TEXT };
        let mut cells: Vec<BoxedView> = vec![
            SizedBox::width(16.0).boxed(),
            sized(
                f64::from(spec::NAV_ICON),
                f64::from(spec::NAV_ICON),
                filled(icon, 4.0),
            )
            .boxed(),
            SizedBox::width(12.0).boxed(),
            Expanded::new(text(spec::NAV_ITEMS[index], 14.0, label, REGULAR)).boxed(),
        ];
        if index == spec::BADGE_ITEM {
            cells.push(
                pill(
                    spec::BADGE_COUNT.to_string(),
                    20.0,
                    7.0,
                    spec::BADGE_BG,
                    WHITE,
                )
                .boxed(),
            );
            cells.push(SizedBox::width(12.0).boxed());
        }
        let item = MouseRegion::new()
            .on_enter(move |ctx, _, _| hovered.set(ctx, true))
            .on_exit(move |ctx, _, _| hovered.set(ctx, false))
            .child(
                GestureDetector::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_tap(move |ctx| nav.set(ctx, index))
                    .child(
                        Container::new()
                            .height(f64::from(spec::NAV_HEIGHT))
                            .decoration(decoration)
                            .child(Row::new(cells)),
                    ),
            );
        crate::style::tuned(item)
    }
}

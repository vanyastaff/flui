//! Cupertino's selection toolbar: the commands of a touch selection on a
//! rounded bar with an arrow pointing at the selection, in pages a chevron
//! steps between.
//!
//! Flutter 3.50.2 builds it in `CupertinoTextSelectionToolbar`
//! (`cupertino/text_selection_toolbar.dart:22-58` for the sizes and colours,
//! 133-149 and 430-441 for the shadow, 236-500 for the shape, 694-746 for
//! the chevrons)
//! and `CupertinoTextSelectionToolbarButton`
//! (`cupertino/text_selection_toolbar_button.dart:14-32` for the style and
//! the padding). The bar is `0xFFF6F6F6`, `0xFF222222` in the dark, with
//! corners of radius 8, a 14 x 7 arrow and, in the light only, a black
//! shadow at 20 % blurred over 15 px; the labels are 15 pt, spaced by −0.15,
//! black or white; the dividers between commands are one device pixel of
//! `0xFFD6D6D6`, `0xFF424242` in the dark.
//!
//! The arrow takes its side and its x from the [`ToolbarPlacementWatch`]
//! the host writes when it places the bar, so it points the way the toolbar
//! was placed. Flutter's shape instead reads its own global position at
//! layout and decides the side again (`_isAbove`, line 276), against a rule
//! of its own that can disagree with where the layout delegate put the bar.
//! The bar reserves the arrow's 7 px on both sides and draws the arrow on
//! the placed side, so its size does not depend on the side; the far band
//! stays empty and takes no touch. The host places the whole box, so the
//! bar stands 7 px further from the window's edge than Flutter's, and a
//! toolbar needs 7 px more room above the line than Flutter's to stand
//! there. No arrow is drawn where the selection's line reaches inside the box:
//! the toolbar covers it. A toolbar under the line that the window pushed up over
//! the handle still points at the line.
//! Flutter's back chevron points left and
//! sits at the left under a right-to-left direction too; here the pages
//! mirror and each chevron points the way its button steps.
//!
//! Flutter shows this toolbar on iOS, Android and Fuchsia
//! (`CupertinoAdaptiveTextSelectionToolbar.build`,
//! `cupertino/adaptive_text_selection_toolbar.dart:211-225`); under any other
//! [`PlatformConvention`] a touch shows the plain toolbar, and a secondary click
//! the menu of `selection_popup`, which Flutter shows for both. The toolbar is
//! built in the overlay, so its colours
//! follow the app's `CupertinoTheme`, not one a page wraps the selection in.
//! A button is tinted while a tap on it is held, until the contact lifts or
//! moves past the tap slop. The bar cuts its buttons to its rounded corners,
//! where they take no touch either.
//! A label wider than its page ends in an ellipsis. A page turns on a chevron or
//! a horizontal fling, over the 125 ms fades of Flutter (line 58), and the bar
//! runs to the next page's width under the second. Flutter turns one page for two
//! taps within a fade and swipes left to right in either direction; here both taps
//! count and the swipe mirrors with the pages.

use std::rc::Rc;
use std::time::Duration;

use flui_sdk::foundation::{Listenable, TextDirection};
use flui_sdk::geometry::{EdgeInsets, Offset, Point, Radius, Rect, Size};
use flui_sdk::painting::paint::{Paint, Path, StrokeCap, StrokeJoin};
use flui_sdk::painting::styling::{BorderRadius, BoxDecoration, BoxShadow, Color};
use flui_sdk::painting::typography::{FontWeight, TextOverflow, TextStyle};
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::platform::{Brightness, TargetPlatform};
use flui_sdk::rendering::{BoxConstraints, HitTestBehavior};
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::{MediaQuery, PlatformConvention};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::node::{ControlTap, InteractiveNode};
use flui_sdk::widgets::{
    Center, ClipRRect, ConstrainedBox, CustomPaint, DecoratedBox, DefaultTextStyle, Directionality,
    ExcludeSemantics, MenuItem, Padding, PlainSelectionMenu, SelectionMenu, SelectionPopup,
    Semantics, Text, ToolbarPageStep, ToolbarPages, ToolbarPlacementWatch, ToolbarSide,
    WidgetState, WidgetStatesController,
};

use crate::colors::CupertinoDynamicColor;
use crate::selection_popup::CupertinoSelectionPopup;
use crate::theme::CupertinoTheme;

/// The bar's corner radius, Flutter's `_kToolbarBorderRadius`.
const CORNER_RADIUS: f64 = 8.0;

/// The arrow's base width and height, Flutter's `_kToolbarArrowSize`.
const ARROW_WIDTH: f64 = 14.0;
const ARROW_HEIGHT: f64 = 7.0;

/// The chevron's side and stroke, Flutter's `_kToolbarChevronSize` and
/// `_kToolbarChevronThickness`.
const CHEVRON_SIZE: f64 = 10.0;
const CHEVRON_THICKNESS: f64 = 2.0;

/// A button's padding inside the bar. Flutter pads a button by 18 px above
/// and below and lets the shape cut the arrow's 7 px off each side, which
/// leaves 11 px in the bar; here the arrow's band lies outside the button.
const BUTTON_PADDING_X: f64 = 16.0;
const BUTTON_PADDING_Y: f64 = 18.0 - ARROW_HEIGHT;

/// A button's least width, `CupertinoButton`'s `kCupertinoButtonMinSize`.
const MIN_TARGET: f64 = 44.0;

/// The label's size and spacing, Flutter's `_kToolbarButtonFontStyle`.
const FONT_SIZE: f64 = 15.0;
const LETTER_SPACING: f64 = -0.15;

/// How long a page fades out, and the next one in, Flutter's
/// `_kToolbarTransitionDuration`.
const PAGE_FADE: Duration = Duration::from_millis(125);

/// The shadow's opacity and blur, in the light only.
const SHADOW_OPACITY: f64 = 0.2;
const SHADOW_BLUR: f64 = 15.0;

const BACKGROUND: CupertinoDynamicColor = CupertinoDynamicColor::with_brightness(
    Color::rgb(0xF6, 0xF6, 0xF6),
    Color::rgb(0x22, 0x22, 0x22),
);
const DIVIDER: CupertinoDynamicColor = CupertinoDynamicColor::with_brightness(
    Color::rgb(0xD6, 0xD6, 0xD6),
    Color::rgb(0x42, 0x42, 0x42),
);
const LABEL: CupertinoDynamicColor =
    CupertinoDynamicColor::with_brightness(Color::BLACK, Color::WHITE);

/// The highlight of a pressed button, Flutter's `_kToolbarPressedColor`.
const PRESSED: CupertinoDynamicColor = CupertinoDynamicColor::with_brightness(
    Color::rgba(0x00, 0x00, 0x00, 0x10),
    Color::rgba(0xFF, 0xFF, 0xFF, 0x10),
);

/// The selection menu [`CupertinoApp`](crate::CupertinoApp) gives the
/// selection areas and text fields beneath it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CupertinoSelectionMenu;

/// One command of the toolbar: `child` centred in its padding, `item`'s label heard,
/// `item` performed on a tap, `pressed` painted behind it while a tap on it is
/// held. It never takes the focus, so the field keeps it and its input
/// session.
#[derive(Clone, StatefulView)]
struct ToolbarButton {
    child: BoxedView,
    item: MenuItem,
    pressed: Color,
}

/// The state of a [`ToolbarButton`]: the states its node writes.
#[derive(Debug)]
struct ToolbarButtonState {
    states: WidgetStatesController,
}

impl StatefulView for ToolbarButton {
    type State = ToolbarButtonState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ToolbarButtonState {
            states: WidgetStatesController::default(),
        }
    }
}

impl ViewState<ToolbarButton> for ToolbarButtonState {
    fn build(&self, view: &ToolbarButton, _ctx: &dyn BuildContext) -> impl IntoView {
        let item = view.item.clone();
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label(view.item.label())
            .child(
                InteractiveNode::new(toolbar_button_look(
                    view.child.clone(),
                    &self.states,
                    view.pressed,
                ))
                .behavior(HitTestBehavior::Opaque)
                .tap(ControlTap::new().on_tap(move |ctx| {
                    let _ = item.perform(ctx);
                }))
                .states(self.states.clone()),
            )
    }
}

/// The highlight of a pressed button, over the whole of it. It follows the
/// press with a repaint and no build.
#[derive(Debug)]
struct PressPainter {
    states: WidgetStatesController,
    color: Color,
}

impl CustomPainter for PressPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        if self.states.value().contains_state(WidgetState::Pressed) {
            let whole = Rect::from_origin_size(Point::ZERO, ctx.size());
            ctx.canvas().draw_rect(whole, &Paint::fill(self.color));
        }
    }

    fn writes_text(&self) -> bool {
        false
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn std::any::Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| !old.states.is_same(&self.states) || old.color != self.color)
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::new(self.states.clone()))
    }
}

/// A button's box with the highlight of its press behind it, without its role
/// and tap: what a command and a page button draw, since [`ToolbarPages`] gives the latter
/// its own.
fn toolbar_button_look(
    child: BoxedView,
    states: &WidgetStatesController,
    pressed: Color,
) -> BoxedView {
    CustomPaint::new()
        .painter(PressPainter {
            states: states.clone(),
            color: pressed,
        })
        .child(toolbar_button_box(child))
        .boxed()
}

/// A button's box: `child` centred in the button's padding.
fn toolbar_button_box(child: BoxedView) -> BoxedView {
    ConstrainedBox::new(BoxConstraints::new(
        MIN_TARGET,
        f64::INFINITY,
        0.0,
        f64::INFINITY,
    ))
    .child(
        Padding::new(EdgeInsets::symmetric(BUTTON_PADDING_Y, BUTTON_PADDING_X)).child(
            Center::new()
                .width_factor(1.0)
                .height_factor(1.0)
                .child(ExcludeSemantics::new().child(child)),
        ),
    )
    .boxed()
}

/// The chevron of a page button: half a square turned by 45 degrees, its
/// point toward the way the button steps on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ChevronPainter {
    color: Color,
    points_left: bool,
}

impl CustomPainter for ChevronPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size().width.min(ctx.size().height);
        // Flutter's `_CupertinoChevronPainter`: a quarter of the side off
        // the centre centres the half square.
        let (shift, tip_x) = if self.points_left {
            (size / 4.0, 0.0)
        } else {
            (-size / 4.0, size)
        };
        let top = Point::new(size / 2.0 + shift, 0.0);
        let tip = Point::new(tip_x + shift, size / 2.0);
        let bottom = Point::new(size / 2.0 + shift, size);
        let paint = Paint::stroke(self.color, CHEVRON_THICKNESS)
            .with_stroke_cap(StrokeCap::Round)
            .with_stroke_join(StrokeJoin::Round);
        let canvas = ctx.canvas();
        canvas.draw_line(top, tip, &paint);
        canvas.draw_line(tip, bottom, &paint);
    }

    fn writes_text(&self) -> bool {
        false
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn std::any::Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old != self)
    }
}

/// The arrow under or over the bar, toward the selection, at the side and
/// x of the toolbar's last placement.
#[derive(Debug)]
struct ArrowPainter {
    placement: ToolbarPlacementWatch,
    color: Color,
}

impl ArrowPainter {
    /// The arrow's three corners in the toolbar's coordinates, base first,
    /// for a toolbar of `size`: none before the first placement, on a bar
    /// too narrow for the arrow between its corners, or where the anchor lies
    /// inside the box, which a toolbar that covers the selection has.
    fn triangle(&self, size: Size) -> Option<[Point<f64>; 3]> {
        let placement = self.placement.get()?;
        let half = ARROW_WIDTH / 2.0;
        let (low, high) = (CORNER_RADIUS + half, size.width - CORNER_RADIUS - half);
        if low > high || low.is_nan() || high.is_nan() {
            return None;
        }
        let x = placement.anchor().dx;
        let x = if x.is_finite() {
            x.clamp(low, high)
        } else {
            low
        };
        // A toolbar with room on neither side covers the selection: its
        // anchor lies inside the box, and an arrow would point away from it.
        let anchor_y = placement.anchor().dy;
        let beyond = match placement.side() {
            ToolbarSide::Above => anchor_y >= size.height,
            ToolbarSide::Below => anchor_y <= 0.0,
        };
        if !beyond {
            return None;
        }
        // The base runs a pixel into the bar, so no seam shows between them.
        let (base, tip) = match placement.side() {
            ToolbarSide::Above => (size.height - ARROW_HEIGHT - 1.0, size.height),
            ToolbarSide::Below => (ARROW_HEIGHT + 1.0, 0.0),
        };
        Some([
            Point::new(x - half, base),
            Point::new(x + half, base),
            Point::new(x, tip),
        ])
    }
}

impl CustomPainter for ArrowPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let Some([left, right, tip]) = self.triangle(ctx.size()) else {
            return;
        };
        let mut path = Path::new();
        path.move_to(left);
        path.line_to(tip);
        path.line_to(right);
        path.close();
        ctx.canvas().draw_path(&path, &Paint::fill(self.color));
    }

    /// A rebuilt toolbar may bring another watch, whose placement this
    /// painter cannot compare with the old one's, so every rebuild repaints:
    /// the toolbar rebuilds when its items or its theme change, not per
    /// frame.
    fn writes_text(&self) -> bool {
        false
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        true
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::new(self.placement.clone()))
    }
}

impl SelectionMenu for CupertinoSelectionMenu {
    fn toolbar(
        &self,
        items: &[MenuItem],
        placement: &ToolbarPlacementWatch,
        ctx: &dyn BuildContext,
    ) -> BoxedView {
        if !matches!(
            PlatformConvention::of(ctx),
            TargetPlatform::iOS | TargetPlatform::Android | TargetPlatform::Fuchsia
        ) {
            return PlainSelectionMenu.toolbar(items, placement, ctx);
        }
        let background = BACKGROUND.resolve_from(ctx);
        let label_color = LABEL.resolve_from(ctx);
        let divider = DIVIDER.resolve_from(ctx);
        let pressed = PRESSED.resolve_from(ctx);
        let ratio = MediaQuery::device_pixel_ratio_of(ctx)
            .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
            .unwrap_or(1.0);
        let style = TextStyle::default()
            .with_color(label_color)
            .with_font_size(FONT_SIZE)
            .with_letter_spacing(LETTER_SPACING)
            .with_font_weight(FontWeight::W400);
        let buttons: Vec<BoxedView> = items
            .iter()
            .map(|item| {
                ToolbarButton {
                    child: DefaultTextStyle::new(
                        style.clone(),
                        Text::new(item.label().to_owned())
                            .max_lines(1)
                            .overflow(TextOverflow::Ellipsis),
                    )
                    .boxed(),
                    item: item.clone(),
                    pressed,
                }
                .boxed()
            })
            .collect();
        let pages = ToolbarPages::new(buttons)
            .divider(divider, 1.0 / ratio)
            .transition(PAGE_FADE)
            .page_button(move |step, states, ctx| {
                let rtl = Directionality::maybe_of(ctx) == Some(TextDirection::Rtl);
                let points_left = (step == ToolbarPageStep::Back) != rtl;
                toolbar_button_look(
                    CustomPaint::new()
                        .size(Size::new(CHEVRON_SIZE, CHEVRON_SIZE))
                        .painter(ChevronPainter {
                            color: label_color,
                            points_left,
                        })
                        .boxed(),
                    states,
                    pressed,
                )
            });
        let shadow = (CupertinoTheme::brightness_of(ctx) == Brightness::Light).then(|| {
            vec![BoxShadow::new(
                Color::BLACK.with_opacity(SHADOW_OPACITY),
                Offset::ZERO,
                SHADOW_BLUR,
                0.0,
            )]
        });
        let bar = DecoratedBox::new(
            BoxDecoration::with_color(background)
                .set_border_radius(Some(BorderRadius::all(Radius::circular(CORNER_RADIUS))))
                .set_box_shadow(shadow),
        )
        .child(ClipRRect::circular(CORNER_RADIUS).child(pages));
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Toolbar)
            .child(
                CustomPaint::new()
                    .foreground_painter(ArrowPainter {
                        placement: placement.clone(),
                        color: background,
                    })
                    .child(Padding::new(EdgeInsets::symmetric(ARROW_HEIGHT, 0.0)).child(bar)),
            )
            .boxed()
    }

    fn popup(&self) -> Rc<dyn SelectionPopup> {
        Rc::new(CupertinoSelectionPopup::default())
    }
}

//! Material's selection toolbar: the commands of a touch selection on a
//! card with a round end at each side, 44 px tall, raised one level.
//!
//! Flutter 3.50.2 builds it in `TextSelectionToolbar`
//! (`material/text_selection_toolbar.dart:24` for the height,
//! `_TextSelectionToolbarContainer` at 763-803 for the card, the overflow
//! button at 805-834) and `TextSelectionToolbarTextButton`
//! (`material/text_selection_toolbar_text_button.dart:43-44` and 79-118 for
//! the padding, 136-181 for the colours and the style). The card is white,
//! `0xFF424242` under the dark baseline, and the theme's `surface` once a
//! theme sets its own; the labels are black, white in the dark, and the
//! theme's `on_surface` once a theme sets its own. The overflow button is
//! the `more_vert` icon, `arrow_back` once the toolbar expands into a column,
//! in the scheme's `on_surface_variant`.
//! A button shows a press and a hover in the colour of its label or icon, as `TextButton` and
//! `IconButton` do.
//!
//! Flutter shows this toolbar on Android only
//! (`AdaptiveTextSelectionToolbar.build`,
//! `material/adaptive_text_selection_toolbar.dart:308-334`); under any other
//! [`PlatformConvention`] the menu shows the plain toolbar, which the iOS and
//! desktop looks are still to replace. The popup a secondary click opens
//! stays the plain one: Flutter's desktop menu (`DesktopTextSelectionToolbar`)
//! is another look.

use std::rc::Rc;

use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{EdgeInsets, Radius};
use flui_sdk::painting::Alignment;
use flui_sdk::painting::paint::Clip;
use flui_sdk::painting::styling::{BorderRadius, Color};
use flui_sdk::painting::typography::{FontWeight, TextStyle};
use flui_sdk::platform::TargetPlatform;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::BoxedView;
use flui_sdk::view::EventContext;
use flui_sdk::view::environment::PlatformConvention;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::node::Description;
use flui_sdk::widgets::{
    Align, AnimatedBuilder, ConstrainedBox, DefaultTextStyle, Directionality, Icon, IconData,
    MenuItem, Padding, PlainSelectionMenu, SelectionMenu, SelectionPopup, Semantics, Text,
    ToolbarItems, ToolbarItemsController, ToolbarPlacementWatch, ToolbarUnfold,
    WidgetStateProperty, WidgetsMessages,
};

use crate::color_scheme::ColorScheme;

use crate::elevated_button::pressed_hovered_overlay;
use crate::ink_well::InkWell;
use crate::material::Material;
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// The toolbar's height, Flutter's `_kToolbarHeight`.
const TOOLBAR_HEIGHT: f64 = 44.0;

/// A button's least width and height, Flutter's `kMinInteractiveDimension`. The row caps the
/// height at the toolbar's; a row of the open column has all of it.
const MIN_TARGET: f64 = 48.0;

/// A button's padding at an end of the row, Flutter's `_kEndPadding`.
const END_PADDING: f64 = 14.5;

/// A button's padding between two others, Flutter's `_kMiddlePadding`.
const MIDDLE_PADDING: f64 = 9.5;

/// The card's colour over the light and the dark baseline surface.
const CARD_LIGHT: Color = Color::rgb(0xFF, 0xFF, 0xFF);
const CARD_DARK: Color = Color::rgb(0x42, 0x42, 0x42);

/// The `more_vert` and `arrow_back` icons, in the upstream numbering of the
/// "Material Icons" face.
const MORE_VERT: u32 = 0xE5D4;
const ARROW_BACK: u32 = 0xE5C4;

/// The selection menu [`MaterialApp`](crate::MaterialApp) gives the
/// selection areas and text fields beneath it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MaterialSelectionMenu;

/// The card's and the labels' colours under `scheme`: Flutter keeps the
/// Android menu's own white and black (`0xFF424242` and white in the dark)
/// while the scheme's surface and on-surface are the baseline's.
fn toolbar_colors(scheme: &ColorScheme) -> (Color, Color) {
    let (baseline, card, label) = if scheme.brightness == flui_sdk::platform::Brightness::Dark {
        (ColorScheme::dark(), CARD_DARK, Color::WHITE)
    } else {
        (ColorScheme::light(), CARD_LIGHT, Color::BLACK)
    };
    let card = if scheme.surface == baseline.surface {
        card
    } else {
        scheme.surface
    };
    let label = if scheme.on_surface == baseline.on_surface {
        label
    } else {
        scheme.on_surface
    };
    (card, label)
}

/// The padding of the button at `index` of `count`, Flutter's
/// `TextSelectionToolbarTextButton.getPadding`: the end padding toward an
/// end of the row, the middle one between two buttons.
fn button_padding(index: usize, count: usize) -> (f64, f64) {
    let start = if index == 0 {
        END_PADDING
    } else {
        MIDDLE_PADDING
    };
    let end = if index + 1 == count {
        END_PADDING
    } else {
        MIDDLE_PADDING
    };
    (start, end)
}

/// One button of the toolbar: `child` shown at `align` in the room its
/// padding leaves and naming it, `tap` run on a tap, a press and a hover shown in `ink`. It never
/// takes the focus, so the field keeps it and its input
/// session.
#[track_caller]
fn toolbar_button(
    child: BoxedView,
    padding: (f64, f64),
    direction: TextDirection,
    align: Alignment,
    ink: Color,
    tap: impl Fn(&mut EventContext<'_>) + 'static,
) -> BoxedView {
    let (left, right) = match direction {
        TextDirection::Ltr => padding,
        TextDirection::Rtl => (padding.1, padding.0),
    };
    flui_sdk::widgets::ExcludeFocus::new(
        InkWell::new()
            .description(Description::container(SemanticsRole::Button))
            .on_tap(move |ctx| tap(ctx))
            .overlay_color(WidgetStateProperty::resolve_with(move |states| {
                pressed_hovered_overlay(states, ink)
            }))
            .child(
                ConstrainedBox::new(BoxConstraints::new(
                    MIN_TARGET,
                    f64::INFINITY,
                    MIN_TARGET,
                    f64::INFINITY,
                ))
                .child(
                    Padding::new(EdgeInsets::new(0.0, right, 0.0, left)).child(
                        Align::new(align)
                            .width_factor(1.0)
                            .height_factor(1.0)
                            .child(child),
                    ),
                ),
            ),
    )
    .boxed()
}

impl SelectionMenu for MaterialSelectionMenu {
    fn toolbar(
        &self,
        items: &[MenuItem],
        placement: &ToolbarPlacementWatch,
        ctx: &dyn BuildContext,
    ) -> BoxedView {
        if PlatformConvention::of(ctx) != TargetPlatform::Android {
            return PlainSelectionMenu.toolbar(items, placement, ctx);
        }
        AndroidToolbar {
            items: items.to_vec(),
            placement: placement.clone(),
        }
        .boxed()
    }

    fn popup(&self) -> Rc<dyn SelectionPopup> {
        PlainSelectionMenu.popup()
    }
}

/// The card of the Android toolbar, which grows from its row into its column.
#[derive(Clone, StatefulView)]
struct AndroidToolbar {
    items: Vec<MenuItem>,
    placement: ToolbarPlacementWatch,
}

/// Whether the toolbar shows its column.
#[derive(Debug)]
struct AndroidToolbarState(ToolbarItemsController);

impl std::fmt::Debug for AndroidToolbar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidToolbar")
            .field("items", &self.items.len())
            .finish_non_exhaustive()
    }
}

impl StatefulView for AndroidToolbar {
    type State = AndroidToolbarState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AndroidToolbarState(ToolbarItemsController::new())
    }
}

impl ViewState<AndroidToolbar> for AndroidToolbarState {
    fn did_update_view(&mut self, old_view: &AndroidToolbar, new_view: &AndroidToolbar) {
        if old_view.items.len() != new_view.items.len() {
            // Other commands start from their row.
            self.0 = ToolbarItemsController::new();
        }
    }

    fn build(&self, view: &AndroidToolbar, ctx: &dyn BuildContext) -> impl IntoView {
        let scheme =
            Theme::maybe_of(ctx).map_or_else(ColorScheme::light, |theme| theme.color_scheme);
        let (card, label_color) = toolbar_colors(&scheme);
        let icon_color = scheme.on_surface_variant;
        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        // Flutter's button replaces the ambient style with its own
        // (`ButtonStyleButton` installs a `DefaultTextStyle`), so the
        // `Material` card's body style does not reach the labels.
        let style = TextStyle::default()
            .with_color(label_color)
            .with_font_weight(FontWeight::W400);
        // Flutter's Android buttons align their label at the start
        // (`AlignmentDirectional.centerStart`), which shows in the open
        // column, where every row is as wide as the widest; the overflow
        // button is an `IconButton`, which centres its icon.
        let start = match direction {
            TextDirection::Ltr => Alignment::CENTER_LEFT,
            TextDirection::Rtl => Alignment::CENTER_RIGHT,
        };
        let count = view.items.len();
        let buttons: Vec<BoxedView> = view
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let chosen = item.clone();
                toolbar_button(
                    DefaultTextStyle::new(
                        style.clone(),
                        Text::new(item.label().to_owned()).direction(direction),
                    )
                    .boxed(),
                    button_padding(index, count),
                    direction,
                    start,
                    label_color,
                    move |ctx| {
                        let _ = chosen.perform(ctx);
                    },
                )
            })
            .collect();
        let row = ToolbarItems::new(buttons)
            .controller(self.0.clone())
            .row_height(TOOLBAR_HEIGHT)
            .overflow_button(move |controller, ctx| {
                let (glyph, label) = if controller.is_expanded() {
                    (
                        IconData {
                            match_text_direction: true,
                            ..IconData::new(ARROW_BACK).with_font_family("Material Icons")
                        },
                        WidgetsMessages::BACK.resolve(ctx),
                    )
                } else {
                    (
                        IconData::new(MORE_VERT).with_font_family("Material Icons"),
                        WidgetsMessages::MORE.resolve(ctx),
                    )
                };
                let controller = controller.clone();
                toolbar_button(
                    Icon::new(glyph)
                        .color(icon_color)
                        .semantic_label(label)
                        .boxed(),
                    (0.0, 0.0),
                    direction,
                    Alignment::CENTER,
                    icon_color,
                    move |_ctx| controller.toggle(),
                )
            });
        let card = Material::new()
            .color(card)
            .elevation(1.0)
            .shape(MaterialShape::RoundedRect(BorderRadius::all(
                Radius::circular(TOOLBAR_HEIGHT / 2.0),
            )))
            .clip_behavior(Clip::AntiAlias)
            .child(
                ConstrainedBox::new(BoxConstraints::new(
                    0.0,
                    f64::INFINITY,
                    TOOLBAR_HEIGHT,
                    f64::INFINITY,
                ))
                .child(row),
            )
            .boxed();
        let controller = self.0.clone();
        let placement = view.placement.clone();
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Toolbar)
            .child(AnimatedBuilder::new(Rc::new(self.0.clone()), move || {
                ToolbarUnfold::new(controller.is_expanded(), TOOLBAR_HEIGHT, &placement)
                    .child(card.clone())
            }))
    }
}

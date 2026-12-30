//! Cupertino's popup of a selection's commands, which a secondary click opens on
//! a desktop: the look of a macOS context menu.
//!
//! Flutter 3.50.2 draws it in `CupertinoDesktopTextSelectionToolbar`
//! (`cupertino/desktop_text_selection_toolbar.dart:16-45` for the sizes and
//! colours, 100-125 for the blur) and `CupertinoDesktopTextSelectionToolbarButton`
//! (`cupertino/desktop_text_selection_toolbar_button.dart:15-28` for the label,
//! 78-122 for the hover), measured there from macOS 13.2. The panel is 222 px
//! wide with corners of radius 8, two thirds opaque over a blurred and saturated
//! backdrop; the item under the mouse takes the theme's primary colour and its
//! label the contrasting one.
//! On a surface past the window's edge, where the window cannot filter what
//! lies behind, the panel is opaque ([`MenuStyle::backdrop`]). An open menu keeps the
//! theme it opened in.
//!
//! Flutter's shapes are superellipses; here the corners are circular, which
//! differs by less than a pixel at this radius. Flutter's panel takes no arrow
//! keys, focus or key labels; this one is [`MenuPopup`], which has them, the
//! dimmer key labels and the disabled items of a macOS menu in
//! [`CupertinoColors`].

use std::cell::RefCell;
use std::rc::Rc;

use flui_sdk::geometry::{EdgeInsets, Offset, Radius};
use flui_sdk::painting::paint::{ColorMatrix, FilterAmount, FilterLength, ImageFilter};
use flui_sdk::painting::styling::{
    Border, BorderRadius, BorderSide, BorderStyle, BoxDecoration, BoxShadow, Color,
};
use flui_sdk::painting::typography::{FontWeight, TextStyle};
use flui_sdk::platform::TargetPlatform;
use flui_sdk::view::environment::PlatformConvention;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{MenuPopup, MenuPresenter, MenuStyle, PopupOrigin, SelectionPopup};

use crate::colors::{CupertinoColors, CupertinoDynamicColor};
use crate::theme::CupertinoTheme;

/// The panel's width, corners and padding, Flutter's `_kToolbarWidth`,
/// `_kToolbarBorderRadius` and `_kToolbarPadding`.
const WIDTH: f64 = 222.0;
const CORNER_RADIUS: f64 = 8.0;
const PADDING: f64 = 6.0;

/// The backdrop's blur and saturation, Flutter's `_kToolbarBlurSigma` and
/// `_kToolbarSaturationBoost`.
const BLUR_SIGMA: FilterLength = FilterLength::new(20.0);
const SATURATION: FilterAmount = FilterAmount::new(3.0);

/// An item's padding and the height it gives a 14 pt line. Flutter's
/// `_kToolbarButtonPadding` is 2 px above and 5 px below, which sets the label
/// above the middle of its highlight; here the 7 px are shared equally.
const ITEM_PADDING: EdgeInsets = EdgeInsets::new(3.5, 8.0, 3.5, 8.0);
const ITEM_HEIGHT: f64 = 22.0;
/// The corners of an item's highlight.
const ITEM_RADIUS: f64 = 4.0;

const BORDER: CupertinoDynamicColor = CupertinoDynamicColor::with_brightness(
    Color::rgb(0xB8, 0xB8, 0xB8),
    Color::rgb(0x5B, 0x5B, 0x5B),
);
const BACKGROUND: CupertinoDynamicColor = CupertinoDynamicColor::with_brightness(
    Color::rgba(0xFF, 0xFF, 0xFF, 0xB2),
    Color::rgba(0x30, 0x30, 0x30, 0xB2),
);
const LABEL: CupertinoDynamicColor =
    CupertinoDynamicColor::with_brightness(Color::BLACK, Color::WHITE);

/// The colours of the menu under one theme.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MenuColors {
    background: Color,
    border: Color,
    label: Color,
    key: Color,
    disabled: Color,
    separator: Color,
    hover: Color,
    hover_label: Color,
}

impl MenuColors {
    fn of(ctx: &dyn BuildContext) -> Self {
        let theme = CupertinoTheme::of(ctx);
        Self {
            background: BACKGROUND.resolve_from(ctx),
            border: BORDER.resolve_from(ctx),
            label: LABEL.resolve_from(ctx),
            key: CupertinoColors::SECONDARY_LABEL.resolve_from(ctx),
            disabled: CupertinoColors::TERTIARY_LABEL.resolve_from(ctx),
            separator: CupertinoColors::SEPARATOR.resolve_from(ctx),
            hover: theme.primary_color,
            hover_label: theme.primary_contrasting_color,
        }
    }

    fn style(self) -> MenuStyle {
        let text = TextStyle::default()
            .with_font_size(14.0)
            .with_letter_spacing(-0.15)
            .with_font_weight(FontWeight::W400);
        let surface = BoxDecoration::with_color(self.background)
            .set_border(Some(Border::all(BorderSide::new(
                self.border,
                1.0,
                BorderStyle::Solid,
            ))))
            .set_border_radius(Some(BorderRadius::all(Radius::circular(CORNER_RADIUS))))
            .set_box_shadow(Some(vec![BoxShadow::new(
                Color::rgba(0, 0, 0, 60),
                Offset::new(0.0, 4.0),
                10.0,
                0.5,
            )]));
        MenuStyle::new()
            .surface(surface)
            .backdrop(ImageFilter::Compose(vec![
                ImageFilter::blur(BLUR_SIGMA),
                ImageFilter::matrix(ColorMatrix::saturation(SATURATION)),
            ]))
            .width(WIDTH)
            .padding(EdgeInsets::all(PADDING))
            .item_height(ITEM_HEIGHT)
            .item_padding(ITEM_PADDING)
            .item_radius(BorderRadius::all(Radius::circular(ITEM_RADIUS)))
            .hover(self.hover)
            .hover_label(self.hover_label)
            .label(text.clone().with_color(self.label))
            .key(text.with_color(self.key))
            .disabled(self.disabled)
            .separator(self.separator)
    }
}

/// The popup of one field or area under a [`CupertinoApp`](crate::CupertinoApp).
#[derive(Debug, Default)]
pub(crate) struct CupertinoSelectionPopup {
    menu: MenuPopup,
    /// The style of the last build, kept while its colours stand: a field builds
    /// far more often than its menu opens.
    style: RefCell<Option<(MenuColors, Rc<MenuStyle>)>>,
}

impl CupertinoSelectionPopup {
    fn style(&self, ctx: &dyn BuildContext) -> Rc<MenuStyle> {
        let colors = MenuColors::of(ctx);
        let mut kept = self.style.borrow_mut();
        match kept.as_ref() {
            Some((of, style)) if *of == colors => Rc::clone(style),
            _ => {
                let style = Rc::new(colors.style());
                *kept = Some((colors, Rc::clone(&style)));
                style
            }
        }
    }
}

impl SelectionPopup for CupertinoSelectionPopup {
    fn presenter(&self, ctx: &dyn BuildContext, origin: &PopupOrigin) -> MenuPresenter {
        // A phone's or a tablet's menu keeps rows a finger can hit.
        if matches!(
            PlatformConvention::of(ctx),
            TargetPlatform::iOS | TargetPlatform::Android | TargetPlatform::Fuchsia
        ) {
            return self.menu.presenter(ctx, origin);
        }
        self.menu.styled_presenter(ctx, origin, self.style(ctx))
    }

    fn close(&self) {
        self.menu.close();
    }
}

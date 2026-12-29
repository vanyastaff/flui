//! Material's touch handles: a drop in the theme's primary colour, a
//! circle with one square corner that points at the end it moves.
//!
//! Flutter 3.50.2 draws the same shape in `MaterialTextSelectionControls`
//! (`material/text_selection.dart:75-118`, `_TextSelectionHandlePainter` at
//! 290-311): a 22 px circle joined with the square of its top-left quarter,
//! rotated to point up-right for the handle left of its end, up-left for the
//! one right of it and straight up for a caret. FLUI draws the two ends with
//! the square corner in place, which needs no rotation, and turns only the
//! caret's.

use std::f64::consts::FRAC_PI_4;

use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::Radius;
use flui_sdk::painting::Alignment;
use flui_sdk::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Container, HandleInfo, HandleSide, SelectionHandles, Transform};

use crate::color_scheme::ColorScheme;
use crate::theme::Theme;

/// The drop's diameter, Flutter's `_kHandleSize`.
const HANDLE_SIZE: f64 = 22.0;

/// How far a caret's drop rises into the line, Flutter's collapsed anchor
/// `Offset(_kHandleSize / 2, -4)`.
const CARET_RISE: f64 = 4.0;

/// The handles [`MaterialApp`](crate::MaterialApp) gives the selection areas
/// and text fields beneath it: drops in the primary colour of the app's
/// [`Theme`]. Handles are built in the navigator's overlay, above the pages,
/// so a `Theme` a page wraps its content in does not recolour them.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MaterialHandles;

/// Which top corner of a drop is square.
#[derive(Clone, Copy)]
enum SquareCorner {
    TopLeft,
    TopRight,
}

/// A drop in `color` whose `corner` is the one quarter of the circle left
/// square.
fn teardrop(color: Color, corner: SquareCorner) -> Container {
    let round = Radius::circular(HANDLE_SIZE / 2.0);
    let (top_left, top_right) = match corner {
        SquareCorner::TopLeft => (Radius::ZERO, round),
        SquareCorner::TopRight => (round, Radius::ZERO),
    };
    Container::new()
        .width(HANDLE_SIZE)
        .height(HANDLE_SIZE)
        .decoration(
            BoxDecoration::with_color(color)
                .set_border_radius(Some(BorderRadius::only(top_left, top_right, round, round))),
        )
}

/// Whether the drop for `info` stands left of its end, pointing up-right:
/// Flutter's left handle, the start in a left-to-right run and the end in a
/// right-to-left one. The run is the end's own, as Flutter's
/// `TextSelectionPoint.direction` is, so the drops of a word read against
/// its line stand outside it. `None` for a caret.
fn stands_left(info: &HandleInfo) -> Option<bool> {
    match (info.side, info.direction) {
        (HandleSide::Collapsed, _) => None,
        (HandleSide::Start, TextDirection::Ltr) | (HandleSide::End, TextDirection::Rtl) => {
            Some(true)
        }
        _ => Some(false),
    }
}

impl SelectionHandles for MaterialHandles {
    /// A drop in the primary colour of the app's [`Theme`]: the two ends'
    /// with their square corner in place, the caret's turned to point up.
    fn build(&self, info: &HandleInfo, ctx: &dyn BuildContext) -> BoxedView {
        let color = Theme::maybe_of(ctx).map_or(ColorScheme::light().primary, |theme| {
            theme.color_scheme.primary
        });
        match stands_left(info) {
            Some(true) => teardrop(color, SquareCorner::TopRight).boxed(),
            Some(false) => teardrop(color, SquareCorner::TopLeft).boxed(),
            None => Transform::rotation(FRAC_PI_4)
                .child(teardrop(color, SquareCorner::TopLeft))
                .boxed(),
        }
    }

    /// Where Flutter anchors each drop: the square corner on the end, so the
    /// drop lies outside the text it selects, and a caret's top centre
    /// [`CARET_RISE`] up into the line. The drop's own box is the one placed,
    /// so it is what takes a touch.
    fn anchor(&self, info: &HandleInfo) -> Alignment {
        match stands_left(info) {
            Some(true) => Alignment::TOP_RIGHT,
            Some(false) => Alignment::TOP_LEFT,
            // The point CARET_RISE below the top centre goes on the end.
            None => Alignment::new(0.0, 2.0 * CARET_RISE / HANDLE_SIZE - 1.0),
        }
    }
}

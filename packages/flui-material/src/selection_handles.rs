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
/// and text fields beneath it: drops in the primary colour of the [`Theme`]
/// the handle is built under.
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

impl SelectionHandles for MaterialHandles {
    /// The drop's box is laid out with its top centre under the end, and a
    /// translation moves it, its touches included, to where Flutter anchors
    /// it: half a drop aside for a start or an end, so its square corner
    /// sits on the end and the drop lies outside the text it selects, and
    /// [`CARET_RISE`] up into the line for a caret. Only the drop takes a
    /// touch, so the handles of a one-letter selection do not cover each
    /// other.
    fn build(&self, info: &HandleInfo, ctx: &dyn BuildContext) -> BoxedView {
        let color = Theme::maybe_of(ctx).map_or(ColorScheme::light().primary, |theme| {
            theme.color_scheme.primary
        });
        // Flutter's left handle points up-right and sits left of its end; a
        // start in right-to-left text is the right one.
        let leftward = match (info.side, info.text_direction) {
            (HandleSide::Start, TextDirection::Ltr) | (HandleSide::End, TextDirection::Rtl) => true,
            (HandleSide::Collapsed, _) => {
                return Transform::translate(0.0, -CARET_RISE)
                    .child(
                        Transform::rotation(FRAC_PI_4)
                            .child(teardrop(color, SquareCorner::TopLeft)),
                    )
                    .boxed();
            }
            _ => false,
        };
        let (shift, corner) = if leftward {
            (-HANDLE_SIZE / 2.0, SquareCorner::TopRight)
        } else {
            (HANDLE_SIZE / 2.0, SquareCorner::TopLeft)
        };
        Transform::translate(shift, 0.0)
            .child(teardrop(color, corner))
            .boxed()
    }
}

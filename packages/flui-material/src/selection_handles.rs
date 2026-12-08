//! Material's touch handles: a drop in the theme's primary colour, a
//! circle with one square corner that points at the end it moves.
//!
//! Flutter 3.50.2 draws the same shape in `MaterialTextSelectionControls`
//! (`material/text_selection.dart:75-118`, `_TextSelectionHandlePainter` at
//! 290-311): a 22 px circle joined with the square of its top-left quarter,
//! rotated to point up-right for the start, up-left for the end and straight
//! up for a caret. FLUI draws the start and the end with the square corner
//! in place, which needs no transform, and rotates only the caret's.

use std::f64::consts::FRAC_PI_4;

use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::Radius;
use flui_sdk::painting::Alignment;
use flui_sdk::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Container, HandleInfo, HandleSide, SelectionHandles, Transform};

/// The drop's diameter, Flutter's `_kHandleSize`.
const HANDLE_SIZE: f64 = 22.0;

/// How far a caret's drop rises into the line, Flutter's collapsed anchor
/// `Offset(_kHandleSize / 2, -4)`.
const CARET_RISE: f64 = 4.0;

/// The handles [`Theme`](crate::Theme) gives the selection areas and text
/// fields beneath it: drops in `color`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MaterialHandles {
    color: Color,
}

impl MaterialHandles {
    pub(crate) const fn new(color: Color) -> Self {
        Self { color }
    }

    /// A drop whose square corner is `corner`: the one quarter of the circle
    /// left square.
    fn drop(self, corner: Corner) -> Container {
        let round = Radius::circular(HANDLE_SIZE / 2.0);
        let (top_left, top_right) = match corner {
            Corner::TopLeft => (Radius::ZERO, round),
            Corner::TopRight => (round, Radius::ZERO),
        };
        Container::new()
            .width(HANDLE_SIZE)
            .height(HANDLE_SIZE)
            .decoration(
                BoxDecoration::with_color(self.color)
                    .set_border_radius(Some(BorderRadius::only(top_left, top_right, round, round))),
            )
    }
}

/// Which top corner of a drop is square.
#[derive(Clone, Copy)]
enum Corner {
    TopLeft,
    TopRight,
}

impl SelectionHandles for MaterialHandles {
    /// The box is laid out with its top centre under the end. A start or an
    /// end is a box two drops wide, the drop in the half away from the text
    /// it selects, so the square corner sits on the end, as Flutter anchors
    /// it; a caret's drop is centred and rises [`CARET_RISE`] into the line.
    fn build(&self, info: &HandleInfo, _ctx: &dyn BuildContext) -> BoxedView {
        // Flutter's left handle points up-right and sits left of its end; a
        // start in right-to-left text is the right one.
        let leftward = match (info.side, info.text_direction) {
            (HandleSide::Start, TextDirection::Ltr) | (HandleSide::End, TextDirection::Rtl) => true,
            (HandleSide::Collapsed, _) => {
                return Transform::translate(0.0, -CARET_RISE)
                    .child(Transform::rotation(FRAC_PI_4).child(self.drop(Corner::TopLeft)))
                    .boxed();
            }
            _ => false,
        };
        let (alignment, corner) = if leftward {
            (Alignment::TOP_LEFT, Corner::TopRight)
        } else {
            (Alignment::TOP_RIGHT, Corner::TopLeft)
        };
        Container::new()
            .width(2.0 * HANDLE_SIZE)
            .height(HANDLE_SIZE)
            .alignment(alignment)
            .child(self.drop(corner))
            .boxed()
    }
}

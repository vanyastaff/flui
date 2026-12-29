//! Cupertino's touch handles: a 2 px stem the height of the end's line with
//! a 12 px knob on it, above the line at the start and below it at the end.
//!
//! Flutter 3.50.2 draws them in `CupertinoTextSelectionControls`
//! (`cupertino/text_selection.dart:26-54` for the painter, 74-178 for the
//! size, the build and the anchors): the knob of radius 6 overlaps the stem
//! by 1.5 px, the right handle is the left one turned half a turn, and a
//! caret gets an invisible box of the same size, which takes the touch that
//! drags it. Flutter's colour is `CupertinoThemeData.selectionHandleColor`,
//! whose default is `CupertinoColors.systemBlue` (`theme.dart:22-35`), not
//! the primary colour. FLUI's `CupertinoThemeData` has no such field, so the
//! handles are always systemBlue.

use flui_sdk::foundation::TextDirection;
use flui_sdk::painting::Alignment;
use flui_sdk::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Container, HandleInfo, HandleSide, Positioned, SelectionHandles, SizedBox, Stack,
};

use crate::colors::CupertinoColors;

/// The knob's radius, Flutter's `_kSelectionHandleRadius`.
const KNOB_RADIUS: f64 = 6.0;

/// How far the stem runs into the knob, Flutter's
/// `_kSelectionHandleOverlap`.
const KNOB_OVERLAP: f64 = 1.5;

/// The stem's width, twice Flutter's `halfStrokeWidth`.
const STEM_WIDTH: f64 = 2.0;

/// The handles [`CupertinoApp`](crate::CupertinoApp) gives the selection
/// areas and text fields beneath it: stems and knobs in
/// [`CupertinoColors::SYSTEM_BLUE`], resolved for the app's brightness.
/// Handles are built in the navigator's overlay, above the pages, so a
/// `CupertinoTheme` a page wraps its content in does not change them.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CupertinoHandles;

/// Where a handle's knob sits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Knob {
    /// Above the line: Flutter's left handle, the start in a left-to-right
    /// run and the end in a right-to-left one, the run being the end's own.
    Above,
    /// Below the line: Flutter's right handle.
    Below,
    /// None: a caret's handle is an invisible box.
    Hidden,
}

impl Knob {
    fn of(info: &HandleInfo) -> Self {
        match (info.side, info.direction) {
            (HandleSide::Collapsed, _) => Self::Hidden,
            (HandleSide::Start, TextDirection::Ltr) | (HandleSide::End, TextDirection::Rtl) => {
                Self::Above
            }
            _ => Self::Below,
        }
    }
}

/// The handle's height, Flutter's `getHandleSize`: the line, and the part of
/// the knob the stem does not run into.
fn handle_height(line_height: f64) -> f64 {
    line_height + 2.0 * KNOB_RADIUS - KNOB_OVERLAP
}

impl SelectionHandles for CupertinoHandles {
    fn build(&self, info: &HandleInfo, ctx: &dyn BuildContext) -> BoxedView {
        let width = 2.0 * KNOB_RADIUS;
        let height = handle_height(info.line_height);
        let knob = Knob::of(info);
        if knob == Knob::Hidden {
            return SizedBox::new(width, height).boxed();
        }
        let color: Color = CupertinoColors::SYSTEM_BLUE.resolve_from(ctx);
        let circle = Container::new().width(width).height(width).decoration(
            BoxDecoration::with_color(color)
                .set_border_radius(Some(BorderRadius::circular(KNOB_RADIUS))),
        );
        let stem = Container::new()
            .width(STEM_WIDTH)
            .height(info.line_height)
            .color(color);
        let (knob_top, stem_top) = match knob {
            Knob::Above => (0.0, width - KNOB_OVERLAP),
            _ => (info.line_height - KNOB_OVERLAP, 0.0),
        };
        SizedBox::new(width, height)
            .child(Stack::new(vec![
                Positioned::new(stem)
                    .left(KNOB_RADIUS - STEM_WIDTH / 2.0)
                    .top(stem_top)
                    .boxed(),
                Positioned::new(circle).left(0.0).top(knob_top).boxed(),
            ]))
            .boxed()
    }

    /// Flutter's anchors: the bottom of the line at the foot of the stem for
    /// a knob above, at the foot of the stem too for a knob below (the stem
    /// spans the line, the knob hangs under it), and the middle of the part
    /// under the line for a caret's box.
    fn anchor(&self, info: &HandleInfo) -> Alignment {
        anchor_for_height(Knob::of(info), info.line_height)
    }
}

fn anchor_for_height(knob: Knob, line_height: f64) -> Alignment {
    let height = handle_height(line_height);
    if !line_height.is_finite() || line_height < 0.0 || !height.is_finite() || height <= 0.0 {
        return Alignment::CENTER;
    }
    let below_top = match knob {
        Knob::Above => height,
        Knob::Below => line_height,
        Knob::Hidden => line_height + (height - line_height) / 2.0,
    };
    Alignment::new(0.0, 2.0 * (below_top / height) - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_returns_center_for_degenerate_or_non_finite_line_height() {
        for line_height in [-5.0, -10.5, -100.0, f64::NAN, f64::INFINITY] {
            for knob in [Knob::Above, Knob::Below, Knob::Hidden] {
                let anchor = anchor_for_height(knob, line_height);
                assert_eq!(anchor, Alignment::CENTER, "line_height={line_height}");
            }
        }
        // Large finite line height must not overflow `2.0 * below_top`.
        for knob in [Knob::Above, Knob::Below, Knob::Hidden] {
            let anchor = anchor_for_height(knob, f64::MAX);
            assert!(
                anchor.x.is_finite() && anchor.y.is_finite(),
                "expected finite anchor for f64::MAX, got {anchor:?}"
            );
        }
    }
}

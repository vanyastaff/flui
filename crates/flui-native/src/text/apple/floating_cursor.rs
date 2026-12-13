//! Pure floating-cursor gesture state for iOS `UITextInput`
//! (`beginFloatingCursorAtPoint:` / `updateFloatingCursorAtPoint:` /
//! `endFloatingCursor`).
//!
//! Kept host-independent so unit tests run on every CI platform.

#![forbid(unsafe_code)]

use flui_foundation::geometry::{Bounds, Point};

#[derive(Debug, Clone, Copy)]
struct Session {
    origin: Point<f64>,
    anchor: Point<f64>,
}

/// Tracks a UIKit floating-cursor drag session, translating relative drag
/// motion from the initial touch point into target points anchored at the
/// caret's starting position.
#[derive(Debug, Default)]
pub(crate) struct FloatingCursor {
    session: Option<Session>,
}

impl FloatingCursor {
    /// Start a floating-cursor drag at `touch` anchored at `caret_center`.
    /// Non-finite points are ignored.
    pub(crate) fn begin(&mut self, touch: Point<f64>, caret_center: Point<f64>) {
        if !(touch.x.is_finite()
            && touch.y.is_finite()
            && caret_center.x.is_finite()
            && caret_center.y.is_finite())
        {
            self.session = None;
            return;
        }
        self.session = Some(Session {
            origin: touch,
            anchor: caret_center,
        });
    }

    /// Compute the target point in the field for a floating-cursor move to
    /// `touch`, clamped to `bounds` when provided. Returns `None` if no
    /// session is active or `touch` is non-finite.
    #[must_use]
    pub(crate) fn update(
        &mut self,
        touch: Point<f64>,
        bounds: Option<Bounds<f64>>,
    ) -> Option<Point<f64>> {
        let session = self.session?;
        if !(touch.x.is_finite() && touch.y.is_finite()) {
            return None;
        }
        let mut x = session.anchor.x + (touch.x - session.origin.x);
        let mut y = session.anchor.y + (touch.y - session.origin.y);
        if let Some(bounds) = bounds {
            let max_x = bounds.origin.x + bounds.size.width.max(0.0);
            let max_y = bounds.origin.y + bounds.size.height.max(0.0);
            x = x.clamp(bounds.origin.x, max_x);
            y = y.clamp(bounds.origin.y, max_y);
        }
        Some(Point::new(x, y))
    }

    /// End the active floating-cursor session; returns `true` if one was active.
    pub(crate) fn end(&mut self) -> bool {
        self.session.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Bounds, Point, Size};

    use super::FloatingCursor;

    #[test]
    fn floating_cursor_translates_deltas_and_clamps_to_bounds() {
        let mut cursor = FloatingCursor::default();
        assert_eq!(cursor.update(Point::new(10.0, 20.0), None), None);
        assert!(!cursor.end());

        cursor.begin(Point::new(100.0, 50.0), Point::new(40.0, 12.0));
        assert_eq!(
            cursor.update(Point::new(125.0, 55.0), None),
            Some(Point::new(65.0, 17.0))
        );

        let bounds = Bounds::new(Point::new(10.0, 0.0), Size::new(100.0, 30.0));
        assert_eq!(
            cursor.update(Point::new(300.0, -40.0), Some(bounds)),
            Some(Point::new(110.0, 0.0))
        );
        assert_eq!(cursor.update(Point::new(f64::NAN, 0.0), None), None);

        assert!(cursor.end());
        assert_eq!(cursor.update(Point::new(125.0, 55.0), None), None);
    }
}


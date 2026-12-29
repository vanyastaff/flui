//! Where a native view stands in a window's content, in points.

use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size};
use flui_platform::native_view::NativeViewPlacement;

/// Where the box that cuts an upright view stands, from the top left of the content, and what it
/// shows of the view, in the view's own points.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg(any(target_os = "macos", test))]
pub(crate) struct UprightPlace {
    pub(crate) cut: Bounds<f64>,
    pub(crate) shown: Bounds<f64>,
}

#[cfg(any(target_os = "macos", test))]
impl UprightPlace {
    /// Of `placement`, whose transform moves and scales alone, on a surface of `scale`.
    pub(crate) fn of(placement: &NativeViewPlacement, scale: DevicePixelRatio) -> Self {
        let matrix = placement.transform.to_col_major_array();
        // Positive both: the frame shows a part of the view.
        let (across, down) = (matrix[0], matrix[5]);
        let (x, y) = (matrix[12], matrix[13]);
        let visible = placement.visible;
        Self {
            cut: cut(placement, scale),
            shown: Bounds {
                origin: Point::new((visible.left() - x) / across, (visible.top() - y) / down),
                size: Size::new(visible.width() / across, visible.height() / down),
            },
        }
    }
}

/// Where the box that cuts a view stands, from the top left of the content, and how the view's
/// container lies in it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg(any(target_os = "ios", test))]
pub(crate) struct AffinePlace {
    pub(crate) cut: Bounds<f64>,
    /// The middle of the container, from the box's own corner.
    pub(crate) centre: Point<f64>,
    /// How the container is turned and scaled about its middle: `[a, b, c, d]`, as Core Graphics
    /// names them.
    pub(crate) axes: [f64; 4],
}

#[cfg(any(target_os = "ios", test))]
impl AffinePlace {
    /// Of `placement`, whose transform stays in the plane, on a surface of `scale`.
    pub(crate) fn of(placement: &NativeViewPlacement, scale: DevicePixelRatio) -> Self {
        let points = |device: f64| device / scale.get();
        let matrix = placement.transform.to_col_major_array();
        let axes = [matrix[0], matrix[1], matrix[4], matrix[5]];
        let [a, b, c, d] = axes;
        let (visible, size) = (placement.visible, placement.size);
        let (across, down) = (size.width / 2.0, size.height / 2.0);
        Self {
            cut: cut(placement, scale),
            centre: Point::new(
                points(a.mul_add(across, c.mul_add(down, matrix[12])) - visible.left()),
                points(b.mul_add(across, d.mul_add(down, matrix[13])) - visible.top()),
            ),
            axes: axes.map(points),
        }
    }
}

/// What the frame shows of the view, in points.
fn cut(placement: &NativeViewPlacement, scale: DevicePixelRatio) -> Bounds<f64> {
    let points = |device: f64| device / scale.get();
    let visible = placement.visible;
    Bounds {
        origin: Point::new(points(visible.left()), points(visible.top())),
        size: Size::new(points(visible.width()), points(visible.height())),
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Bounds, DevicePixelRatio, Matrix4, Point, Rect, Size};
    use flui_foundation::{IdMint, NativeViewId};
    use flui_platform::native_view::NativeViewPlacement;

    use super::{AffinePlace, UprightPlace};

    fn area(x: f64, y: f64, width: f64, height: f64) -> Bounds<f64> {
        Bounds {
            origin: Point::new(x, y),
            size: Size::new(width, height),
        }
    }

    /// A view of 100 by 50 that `onto` brings to a screen of two device pixels to a point, cut to
    /// `visible`.
    fn shown(onto: Matrix4, visible: Rect<f64>) -> (NativeViewPlacement, DevicePixelRatio) {
        let view: NativeViewId = IdMint::new().next().expect("one is made");
        let placement = NativeViewPlacement::new(view, Size::new(100.0, 50.0), onto, visible);
        (placement, DevicePixelRatio::try_new(2.0).expect("a ratio"))
    }

    /// At (20, 30), drawn at half its size, of which the frame shows all but the left ten points.
    #[test]
    fn a_view_is_cut_where_the_frame_shows_it_and_scaled_inside() {
        let onto = Matrix4::translation(40.0, 60.0, 0.0);
        let (placement, scale) = shown(onto, Rect::from_ltrb(60.0, 60.0, 140.0, 110.0));
        let cut = area(30.0, 30.0, 40.0, 25.0);
        assert_eq!(
            UprightPlace::of(&placement, scale),
            UprightPlace {
                cut,
                shown: area(20.0, 0.0, 80.0, 50.0),
            }
        );
        assert_eq!(
            AffinePlace::of(&placement, scale),
            AffinePlace {
                cut,
                centre: Point::new(15.0, 12.5),
                axes: [0.5, 0.0, 0.0, 0.5],
            }
        );
    }

    /// A quarter turn to the right brings the view's x axis down and its y axis to the left.
    #[test]
    fn a_turned_view_keeps_its_axes() {
        let onto = Matrix4::translation(200.0, 40.0, 0.0)
            * Matrix4::quarter_turns(1)
            * Matrix4::scaling(2.0, 2.0, 1.0);
        let (placement, scale) = shown(onto, Rect::from_ltrb(100.0, 40.0, 200.0, 240.0));
        assert_eq!(
            AffinePlace::of(&placement, scale),
            AffinePlace {
                cut: area(50.0, 20.0, 50.0, 100.0),
                centre: Point::new(25.0, 50.0),
                axes: [0.0, 1.0, -1.0, 0.0],
            }
        );
    }
}

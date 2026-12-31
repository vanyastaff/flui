//! What a gradient over a grid of points holds: a grid of two by two or more at finite places, the
//! smooth curves through its points, a box around its patches, and the way from one to another.

use flui_foundation::geometry::{Lerp, Offset, Point, Rect};
use flui_painting::paint::Paint;
use flui_painting::styling::{
    Color, GradientColorSpace, MeshGradient, MeshGradientError, MeshHandles, MeshPoint,
};
use flui_painting::{Canvas, CommandValues};

fn even(columns: usize, rows: usize) -> MeshGradient {
    MeshGradient::try_even(columns, vec![Color::WHITE; columns * rows]).expect("a grid")
}

fn point(x: f64, y: f64) -> MeshPoint {
    MeshPoint::new(Point::new(x, y), Color::WHITE)
}

fn near(a: Offset<f64>, b: Offset<f64>) -> bool {
    (a.dx - b.dx).abs() < 1e-12 && (a.dy - b.dy).abs() < 1e-12
}

#[test]
fn a_mesh_is_a_whole_grid_at_finite_places() {
    let side = |columns, rows| Err(MeshGradientError::Side { columns, rows });
    let of = |columns: usize, count: usize| {
        MeshGradient::try_new(columns, vec![point(0.0, 0.0); count])
            .map(|mesh| (mesh.columns(), mesh.rows()))
    };
    assert_eq!(of(3, 6), Ok((3, 2)));
    assert_eq!(of(64, 64 * 64), Ok((64, 64)));
    assert_eq!(of(0, 4), side(0, 0));
    assert_eq!(of(1, 4), side(1, 4));
    assert_eq!(of(4, 4), side(4, 1));
    assert_eq!(of(65, 130), side(65, 2));
    assert_eq!(of(2, 130), side(2, 65));
    assert_eq!(of(64, 64 * 65), side(64, 65));
    assert_eq!(
        of(3, 7),
        Err(MeshGradientError::Uneven {
            columns: 3,
            points: 7
        })
    );

    let mut points = vec![point(0.0, 0.0); 4];
    points[2].handles = Some(MeshHandles {
        top: Offset::new(0.0, f64::INFINITY),
        ..MeshHandles::default()
    });
    let refused = MeshGradient::try_new(2, points.clone());
    assert_eq!(refused, Err(MeshGradientError::Place { index: 2 }));
    points[1].at = Point::new(f64::NAN, 0.0);
    let refused = MeshGradient::try_new(2, points.clone());
    assert_eq!(refused, Err(MeshGradientError::Place { index: 1 }));

    points[1].at = Point::new(1e7, 0.0);
    let refused = MeshGradient::try_new(2, points);
    assert_eq!(refused, Err(MeshGradientError::Place { index: 1 }));

    // An endless line of points is refused, not collected.
    let endless = MeshGradient::try_new(2, std::iter::repeat(point(0.0, 0.0)));
    assert!(endless.is_err());
}

#[test]
fn even_colors_stand_at_even_steps() {
    let mesh = even(3, 2);
    let places: Vec<_> = mesh.points().iter().map(|point| point.at).collect();
    let expected = [
        (0.0, 0.0),
        (0.5, 0.0),
        (1.0, 0.0),
        (0.0, 1.0),
        (0.5, 1.0),
        (1.0, 1.0),
    ];
    assert_eq!(places, expected.map(|(x, y)| Point::new(x, y)));
    assert_eq!(mesh.bounds(), Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
}

/// In an even grid every handle is a third of the way to the neighbour on its side, in a grid of many
/// columns too, and none where no neighbour is.
#[test]
fn the_handles_of_an_even_grid_are_a_third_of_the_way() {
    let mesh = even(8, 5);
    let (across, down) = (1.0 / 7.0 / 3.0, 1.0 / 4.0 / 3.0);
    for row in 0..5 {
        for column in 0..8 {
            let handles = mesh.handles(column, row);
            let there = |is_there: bool, way: f64| if is_there { way } else { 0.0 };
            for (is, dx, dy) in [
                (handles.left, there(column > 0, -across), 0.0),
                (handles.right, there(column < 7, across), 0.0),
                (handles.top, 0.0, there(row > 0, -down)),
                (handles.bottom, 0.0, there(row < 4, down)),
            ] {
                assert!(near(is, Offset::new(dx, dy)), "{column}, {row}: {is:?}");
            }
        }
    }
}

#[test]
fn a_curve_passes_its_point_smoothly() {
    // The neighbours in the row stand 0.3 before and 0.6 after, on a slope.
    let mesh = MeshGradient::try_new(
        3,
        [
            point(0.0, 0.0),
            point(0.3, 0.0),
            point(0.3, 0.6),
            point(0.0, 1.0),
            point(0.5, 1.0),
            point(1.0, 1.0),
        ],
    )
    .expect("a grid of 3 by 2");
    let handles = mesh.handles(1, 0);
    // Along the line from the first to the last, (0.3, 0.6), split by the ways 0.3 and 0.6.
    assert!(
        near(handles.left, Offset::new(-0.1 / 3.0, -0.2 / 3.0)),
        "{handles:?}"
    );
    assert!(
        near(handles.right, Offset::new(0.2 / 3.0, 0.4 / 3.0)),
        "{handles:?}"
    );
    // At a side of the grid, straight to the one neighbour; past the side there is none.
    assert!(
        near(handles.bottom, Offset::new(0.2 / 3.0, 1.0 / 3.0)),
        "{handles:?}"
    );
    assert_eq!(handles.top, Offset::ZERO);
    // Points that stand in one place have no way to go.
    let heap = MeshGradient::try_new(3, vec![point(0.5, 0.5); 9]).expect("a grid of 3 by 3");
    assert_eq!(heap.handles(1, 1), MeshHandles::default());
}

#[test]
fn the_box_of_a_mesh_holds_its_handles() {
    let mut points = even(2, 2).points().to_vec();
    points[1].handles = Some(MeshHandles {
        left: Offset::new(0.0, -0.25),
        bottom: Offset::new(0.5, 0.0),
        // Out of the grid, of no patch.
        right: Offset::new(3.0, 0.0),
        top: Offset::new(0.0, -3.0),
    });
    let mesh = MeshGradient::try_new(2, points).expect("a grid of 2 by 2");
    assert_eq!(mesh.bounds(), Rect::from_ltrb(0.0, -0.25, 1.5, 1.0));

    // At each corner two handles are of the patch and two point out of the grid.
    let out = 3.0;
    for (index, left, top, right, bottom) in [
        (0, -out, -out, 1.25, 1.5),
        (1, -1.25, -out, out, 1.5),
        (2, -out, -1.5, 1.25, out),
        (3, -1.25, -1.5, out, out),
    ] {
        let mut points = even(2, 2).points().to_vec();
        points[index].handles = Some(MeshHandles {
            left: Offset::new(left, 0.0),
            top: Offset::new(0.0, top),
            right: Offset::new(right, 0.0),
            bottom: Offset::new(0.0, bottom),
        });
        let mesh = MeshGradient::try_new(2, points).expect("a grid of 2 by 2");
        let wide = if index % 2 == 0 {
            (0.0, 1.25)
        } else {
            (-0.25, 1.0)
        };
        let high = if index < 2 { (0.0, 1.5) } else { (-0.5, 1.0) };
        let wanted = Rect::from_ltrb(wide.0, high.0, wide.1, high.1);
        assert_eq!(mesh.bounds(), wanted, "corner {index}");
    }
}

#[test]
fn a_mesh_moves_to_another_point_by_point() {
    let from = even(3, 3);
    let handles = MeshHandles {
        right: Offset::new(0.3, 0.1),
        ..MeshHandles::default()
    };
    let mut points = from
        .with_point_at(1, 1, Point::new(0.7, 0.3))
        .points()
        .to_vec();
    points[0].handles = Some(handles);
    points[0].color = Color::BLACK;
    let to = MeshGradient::try_new(3, points)
        .expect("a grid of 3 by 3")
        .in_color_space(GradientColorSpace::Srgb);
    let from = even(3, 3);

    let middle = MeshGradient::lerp(&from, &to, 0.5).expect("grids of one size");
    assert!(near(
        Offset::new(middle.points()[4].at.x, middle.points()[4].at.y),
        Offset::new(0.6, 0.4)
    ));
    assert_eq!(
        middle.points()[4].handles,
        None,
        "smooth points stay smooth"
    );
    let bent = middle.handles(0, 0);
    // Half way from the smooth handle, a third of the way to the next point, to the one given.
    assert!(near(
        bent.right,
        Offset::new(f64::midpoint(0.5 / 3.0, 0.3), 0.05)
    ));
    assert_eq!(
        middle.points()[0].color,
        Color::lerp(Color::WHITE, Color::BLACK, 0.5)
    );
    assert_eq!(middle.color_space(), GradientColorSpace::Srgb);

    // One point of a grid that is wider than high gets handles of its own: it leaves from its smooth ones.
    let from = even(4, 3);
    let mut points = from.points().to_vec();
    points[6].handles = Some(handles);
    let to = MeshGradient::try_new(4, points).expect("a grid of 4 by 3");
    let start = MeshGradient::lerp(&from, &to, 0.0).expect("grids of one size");
    assert_eq!(start.points()[6].handles, Some(from.handles(2, 1)));

    let from = even(3, 3);
    assert_eq!(MeshGradient::lerp(&from, &even(3, 2), 0.5), None);
    let other = even(2, 2);
    assert_eq!(MeshGradient::lerp(&from, &other, 0.5), None);
    assert_eq!(from.lerp_to(&other, 0.4), from);
    assert_eq!(from.lerp_to(&other, 0.5), other);
}

#[test]
fn a_recording_tells_two_meshes_apart() {
    let drawn = |mesh: &MeshGradient, rect: Rect<f64>| {
        let mut canvas = Canvas::new();
        canvas.draw_mesh_gradient(mesh, rect, &Paint::fill(Color::WHITE));
        canvas.finish()
    };
    let rect = Rect::from_xywh(10.0, 20.0, 100.0, 50.0);
    let mesh = even(3, 3);
    let list = drawn(&mesh, rect);
    let mut values = CommandValues::default();
    assert_eq!(list.bounds(), Some(rect));
    assert!(list.draws_as(&drawn(&mesh, rect), &mut values));
    assert_eq!(list.fingerprint(), drawn(&mesh, rect).fingerprint());

    let past = mesh.clone().with_point_at(0, 0, Point::new(-0.5, 0.0));
    assert_eq!(
        drawn(&past, rect).bounds().map(|bounds| bounds.left()),
        Some(-40.0)
    );
    let mut handled = mesh.points().to_vec();
    handled[4].handles = Some(mesh.handles(1, 1));
    handled[4].handles.as_mut().expect("just given").top = Offset::new(0.0, -0.1);
    let mut coloured = mesh.points().to_vec();
    coloured[8].color = Color::BLACK;
    let of = |points: Vec<MeshPoint>| MeshGradient::try_new(3, points).expect("a grid of 3 by 3");
    for (what, other) in [
        ("a place", past),
        ("a handle", of(handled)),
        ("a colour", of(coloured)),
        ("the space", mesh.in_color_space(GradientColorSpace::Srgb)),
    ] {
        let other = drawn(&other, rect);
        assert!(!list.draws_as(&other, &mut values), "{what}");
        assert_ne!(list.fingerprint(), other.fingerprint(), "{what}");
    }
}

#[cfg(feature = "serde")]
#[test]
fn a_mesh_is_read_back_as_it_was_written() {
    let mesh = even(3, 2)
        .with_point_at(1, 0, Point::new(0.25, 0.125))
        .in_color_space(GradientColorSpace::LinearSrgb);
    let written = serde_json::to_string(&mesh).expect("a mesh is written");
    let read: MeshGradient = serde_json::from_str(&written).expect("and read");
    assert_eq!(read, mesh);
    let uneven = written.replace("\"columns\":3", "\"columns\":4");
    assert!(serde_json::from_str::<MeshGradient>(&uneven).is_err());
}

//! What an area mesh holds: triangles that fill the areas and nothing else, whatever the rings are.

use flui_foundation::geometry::Rect;
use flui_painting::{AreaMesh, AreaMeshError, Canvas, DrawOp, LineMesh, styling::Color};

type Ring = Vec<[f32; 2]>;

fn mesh(areas: &[Vec<Ring>]) -> AreaMesh {
    let mut builder = AreaMesh::builder();
    for rings in areas {
        builder.area(rings).expect("an area that is cut");
    }
    builder.finish()
}

fn twice(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn triangles(mesh: &AreaMesh) -> Vec<[[f64; 2]; 3]> {
    let points = mesh.outline().points();
    let corner = |at: &u32| {
        let point = points[*at as usize];
        assert!(point[0] < f32::MAX, "a break is no corner");
        point.map(f64::from)
    };
    let corners: Vec<_> = mesh.outline().triangles().iter().map(corner).collect();
    let (whole, rest) = corners.as_chunks::<3>();
    assert_eq!(rest, <&[[f64; 2]]>::default());
    whole.to_vec()
}

fn area_of(ring: &[[f32; 2]]) -> f64 {
    let ends = ring.iter().zip(ring.iter().cycle().skip(1));
    let twice: f64 = ends
        .map(|(a, b)| f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]))
        .sum();
    twice.abs() / 2.0
}

fn covered(mesh: &AreaMesh) -> f64 {
    let each = triangles(mesh).into_iter();
    each.map(|[a, b, c]| twice(a, b, c).abs() / 2.0).sum()
}

/// How many of the triangles hold `at`.
fn holding(mesh: &AreaMesh, at: [f64; 2]) -> usize {
    let holds = |&[a, b, c]: &[[f64; 2]; 3]| {
        let sides = [twice(a, b, at), twice(b, c, at), twice(c, a, at)];
        sides.iter().all(|side| *side > 0.0) || sides.iter().all(|side| *side < 0.0)
    };
    triangles(mesh).iter().filter(|it| holds(it)).count()
}

fn ring_around([x, y]: [f32; 2], corners: u16, radius: impl Fn(u16) -> f32) -> Ring {
    (0..corners)
        .map(|at| {
            let turn = f32::from(at) / f32::from(corners) * std::f32::consts::TAU;
            [x + radius(at) * turn.cos(), y + radius(at) * turn.sin()]
        })
        .collect()
}

/// A lake with a rough shore and islands, the shore short enough to be looked through corner by
/// corner and long enough to be sorted: each place is in one triangle or in none.
///
/// Red-check: a hole is seen from the wrong corner, past the shore between them.
/// ```diff
/// src/display_list/area_mesh/ears.rs
/// -        at = stop;
/// +        at = outer;
/// ```
#[test]
fn an_area_with_holes_is_filled_once() {
    for corners in [24, 400] {
        let rough = |at: u16| 80.0 + f32::from(at.wrapping_mul(7919) % 41);
        let islands = [[70.0, 100.0], [130.0, 90.0], [100.0, 130.0], [100.0, 70.0]];
        let mut rings = vec![ring_around([100.0, 100.0], corners, rough)];
        rings.extend(islands.map(|at| {
            let mut island = ring_around(at, 9, |at| 9.0 + f32::from(at % 3) * 3.0);
            // Whichever way round a ring goes.
            if at[0] > 100.0 {
                island.reverse();
            }
            island
        }));
        let mesh = mesh(std::slice::from_ref(&rings));
        let expected = area_of(&rings[0]) - rings[1..].iter().map(|it| area_of(it)).sum::<f64>();
        let off = (covered(&mesh) - expected).abs();
        assert!(off < expected * 1e-6, "{corners} corners: {off} off");
        let mut inside = 0;
        for (row, column) in (0..220).flat_map(|row| (0..220).map(move |column| (row, column))) {
            // Beside the numbers corners stand at.
            let at = [f64::from(column) + 0.37, f64::from(row) + 0.61];
            let is_in = |ring: &Ring| {
                let ends = ring.iter().zip(ring.iter().cycle().skip(1));
                let crossed = ends.filter(|(a, b)| {
                    let [a, b] = [a.map(f64::from), b.map(f64::from)];
                    (a[1] > at[1]) != (b[1] > at[1])
                        && at[0] < a[0] + (at[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
                });
                crossed.count() % 2 == 1
            };
            let expected = is_in(&rings[0]) && !rings[1..].iter().any(is_in);
            inside += usize::from(expected);
            assert_eq!(holding(&mesh, at), usize::from(expected), "at {at:?}");
        }
        assert!(inside > 10_000, "{inside} places inside");
    }
}

/// Areas of one mesh name their own points, and a ring without an area leaves nothing.
#[test]
fn areas_of_one_mesh_stand_apart() {
    let square = |x: f32| vec![[x, 0.0], [x + 2.0, 0.0], [x + 2.0, 2.0], [x, 2.0], [x, 0.0]];
    let flat = vec![[0.0, 5.0], [9.0, 5.0], [4.0, 5.0]];
    let areas = mesh(&[
        vec![square(0.0)],
        vec![flat.clone(), square(4.0)],
        vec![
            square(10.0),
            flat,
            vec![[10.5, 0.5], [11.5, 0.5], [11.0, 1.5]],
        ],
        vec![vec![]],
    ]);
    assert_eq!(covered(&areas), 4.0 + 4.0 - 0.5);
    assert_eq!(areas.bounds(), Rect::from_ltrb(0.0, 0.0, 12.0, 2.0));
    let points = areas.outline().points().len();
    let corners = areas.outline().triangles().len();
    assert_eq!(areas.size_bytes(), points * 8 + corners * 4);
    assert!(mesh(&[]).is_empty() && mesh(&[vec![vec![[0.0, 0.0]]]]).is_empty());
}

/// Data of maps has rings that cross themselves, touch and run back over themselves; what comes of
/// them is some triangles, in the box of the ring.
#[test]
fn a_ring_that_crosses_itself_ends() {
    let mut random = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |below: u64| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % below) as f32
    };
    for corners in 3..90_u16 {
        // A coarse grid, so that corners meet and three stand on a line.
        let mut ring = || -> Ring { (0..corners).map(|_| [next(12), next(12)]).collect() };
        let rings = [ring(), ring()];
        let mut areas = AreaMesh::builder();
        areas.area(&rings).expect("few corners");
        let mesh = areas.finish();
        for corner in triangles(&mesh).into_iter().flatten() {
            assert!(corner.iter().all(|at| (0.0..=11.0).contains(at)));
        }
    }
}

/// A comb of long teeth takes time that grows with its square: it is given up, what was added
/// before it stays, and there is time for others.
#[test]
fn an_area_that_takes_too_long_is_refused() {
    let teeth = 1_u16 << 15;
    let mut comb: Ring = (0..teeth)
        .flat_map(|tooth| {
            let at = f32::from(tooth);
            [[at, 0.0], [at + 0.5, 1000.0 + (at * 7.0) % 97.0]]
        })
        .collect();
    comb.extend([[f32::from(teeth), 5000.0], [0.0, 5000.0]]);
    let house = [[0.0, 0.0], [4.0, 0.0], [4.0, 3.0]];
    let mut areas = AreaMesh::builder();
    areas.area(&[house]).expect("a house");
    assert_eq!(areas.area(&[&comb]), Err(AreaMeshError::TooTangled));
    areas.area(&[house]).expect("another house");
    assert_eq!(covered(&areas.finish()), 12.0);
    for _ in 0..8 {
        assert_eq!(areas.area(&[&comb]), Err(AreaMeshError::TooTangled));
    }
    let tower = [[0.0, 0.0], [4.0, 0.0], [4.0, 3.0], [2.0, 5.0], [0.0, 3.0]];
    assert_eq!(
        areas.area(&[tower]),
        Err(AreaMeshError::TooTangled),
        "all the time of a mesh is gone"
    );
    assert!(areas.finish().is_empty());
    areas
        .area(&[tower])
        .expect("the next mesh has its own time");
}

/// The sides of a strip have thousands of corners that are no ears, passed at each look for one.
///
/// Red-check: the corners along a side stay.
/// ```diff
/// src/display_list/area_mesh/ears.rs
/// -        let outer = self.drop_flat(outer, outer, &mut steps)?;
/// ```
#[test]
fn a_strip_of_many_points_is_cut_soon() {
    let long = 1_u16 << 15;
    let mut strip: Ring = (0..long).map(|at| [f32::from(at), 0.0]).collect();
    strip.extend((0..long).rev().map(|at| [f32::from(at), 1.0]));
    let mut areas = AreaMesh::builder();
    areas.area(&[strip]).expect("two triangles");
    let areas = areas.finish();
    assert_eq!(covered(&areas), f64::from(long - 1));
    assert_eq!(triangles(&areas).len(), 2);
}

/// A tile may give a hole to the wrong area.
///
/// Red-check: it is outlined.
/// ```diff
/// src/display_list/area_mesh.rs
/// -            (self.ranges).retain(|range| !self.ears.is_outside(range.start as u32));
/// ```
#[test]
fn a_hole_that_lies_outside_is_not_there() {
    let square = |at: f32, side: f32| {
        vec![
            [at, at],
            [at + side, at],
            [at + side, at + side],
            [at, at + side],
        ]
    };
    let mesh = mesh(&[vec![
        square(20.0, 10.0),
        square(0.0, 5.0),
        square(22.0, 2.0),
    ]]);
    assert_eq!(covered(&mesh), 96.0);
    assert_eq!(mesh.bounds(), Rect::from_ltrb(20.0, 20.0, 30.0, 30.0));
    assert_eq!(drawn_sides(&mesh).len(), 8);
}

#[test]
fn a_point_out_of_reach_and_too_many_are_refused() {
    let house = [[0.0, 0.0], [4.0, 0.0], [4.0, 3.0]];
    let mut areas = AreaMesh::builder();
    for bad in [f32::NAN, f32::INFINITY, -2e9] {
        let rings = [house, [[1.0, 1.0], [2.0, bad], [2.0, 2.0]]];
        assert_eq!(areas.area(&rings), Err(AreaMeshError::PointOutOfReach));
    }
    let long: Ring = (0..LineMesh::MAX_POINTS as u32)
        .map(|at| [at as f32, (at % 3) as f32])
        .collect();
    assert_eq!(areas.area(&[&long]), Err(AreaMeshError::TooManyPoints));
    assert!(areas.finish().is_empty(), "none of them left a ring");
}

/// A colour one sees through is laid over what is under it once, where areas meet too.
#[test]
fn a_translucent_area_is_a_layer() {
    let house = vec![vec![[0.0, 0.0], [4.0, 0.0], [4.0, 3.0]]];
    let mesh = mesh(&[house]);
    let ops = |color: Color| -> Vec<&'static str> {
        let mut canvas = Canvas::new();
        canvas.draw_area_mesh(&mesh, color);
        let list = canvas.finish();
        let names = list.iter().map(|command| match command.op {
            DrawOp::SaveLayer { .. } => "layer",
            DrawOp::AreaMesh { color, .. } if color.is_opaque() => "areas",
            DrawOp::RestoreLayer => "end",
            _ => "another",
        });
        names.collect()
    };
    assert_eq!(ops(Color::RED), ["areas"]);
    assert_eq!(ops(Color::RED.with_alpha(90)), ["layer", "areas", "end"]);
    assert_eq!(ops(Color::TRANSPARENT), [""; 0]);
}

/// The segments the outline draws.
fn drawn_sides(mesh: &AreaMesh) -> Vec<[[f32; 2]; 2]> {
    let is_mark = |point: [f32; 2]| point[0] == f32::MAX;
    (mesh.outline().points().windows(4))
        .filter(|four| {
            !is_mark(four[1])
                && !is_mark(four[2])
                && four[0] != LineMesh::RING_BREAK
                && four[3] != LineMesh::RING_BREAK
        })
        .map(|four| [four[1], four[2]])
        .collect()
}

/// Four meshes side by side hold what one does, and draw no line where they meet.
///
/// Red-check: the sides where an area was cut are drawn.
/// ```diff
/// src/display_list/area_mesh/part.rs
/// -            a[axis] == b[axis] && (a[axis] == self.from[axis] || a[axis] == self.to[axis])
/// +            a[axis] == b[axis] && a[axis] == f32::MAX
/// ```
#[test]
fn an_area_is_cut_to_a_part() {
    let shore = |at: u16| 80.0 + f32::from(at.wrapping_mul(7919) % 41);
    // Four bays, so that a part has two pieces of the area on one side of it.
    let bay = |at: u16| if at % 60 < 4 { 20.0 } else { shore(at) };
    let mut rings = vec![ring_around([100.0, 100.0], 240, bay)];
    // One of the holes is in all four parts.
    rings.push(ring_around([140.0, 140.0], 9, |_| 12.0));
    rings.push(ring_around([60.0, 60.0], 9, |_| 5.0));
    let whole = mesh(std::slice::from_ref(&rings));
    let long = |[a, b]: [[f32; 2]; 2]| f64::from((a[0] - b[0]).hypot(a[1] - b[1]));
    let expected: f64 = drawn_sides(&whole).into_iter().map(long).sum();
    assert_eq!(drawn_sides(&whole).len(), 240 + 9 + 9);
    // Through both holes, past them, along a bay and through the points of the shore.
    for cut in [140.0_f32, 60.0, 100.0, 57.5, 133.25, 150.0, 21.0] {
        let sides = [(-50.0, f64::from(cut)), (f64::from(cut), 300.0)];
        let mut sum = 0.0;
        let mut length = 0.0;
        for (left, right) in sides {
            for (top, bottom) in sides {
                let part = Rect::from_ltrb(left, top, right, bottom);
                let mut areas = AreaMesh::builder().within(part);
                areas.area(&rings).expect("a part of the area");
                areas
                    .area(&[[[400.0, 0.0], [410.0, 0.0], [400.0, 9.0]]])
                    .expect("one that is past every part");
                let areas = areas.finish();
                for corner in triangles(&areas).into_iter().flatten() {
                    assert!(
                        (left..=right).contains(&corner[0]) && (top..=bottom).contains(&corner[1])
                    );
                }
                for [a, b] in drawn_sides(&areas) {
                    assert!(a[0] != cut || b[0] != cut, "a line along the cut");
                    assert!(a[1] != cut || b[1] != cut, "a line along the cut");
                }
                sum += covered(&areas);
                length += drawn_sides(&areas).into_iter().map(long).sum::<f64>();
            }
        }
        assert!(
            (sum - covered(&whole)).abs() < 0.01,
            "{sum} of {} covered",
            covered(&whole)
        );
        assert!((length - expected).abs() < 0.01, "{length} of {expected}");
    }
}

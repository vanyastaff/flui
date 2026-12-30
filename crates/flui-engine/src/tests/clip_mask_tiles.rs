//! The coverage of a clip mask beside its definition: every sample of every
//! pixel asked of every link by itself, and nothing decided for two samples
//! together.

use std::sync::Arc;

use flui_foundation::geometry::{Point, RRect, RSuperellipse, Radius, Rect};
use flui_painting::paint::{Path, PathFillType};
use glam::{DAffine2, DVec2, dvec2};

use super::support::{readback_texels, try_test_device_and_queue};
use crate::{
    Error,
    device::{domain::DeviceDomain, encoder::FrameEncoder, pipeline_device::PipelineSource},
    record::{
        clip_chain::{ClipOp, MAX_PATH_COMMANDS},
        clip_contour::ClipContours,
        clip_geometry::ValidatedClip,
    },
    replay::clip_mask::{ClipMaskPipeline, tiles::MaskTiles},
    resources::GpuResources,
};

/// What a link holds, as its definition asks a point.
#[derive(Clone, Debug)]
enum Shape {
    /// A box and the radii of its corners, top left, top right, bottom right
    /// and bottom left, bent along `|x|^n + |y|^n = 1`.
    Box {
        ends: [DVec2; 2],
        radii: [DVec2; 4],
        power: i32,
    },
    /// Closed contours of straight edges.
    Path {
        contours: Vec<Vec<DVec2>>,
        even_odd: bool,
    },
}

impl Shape {
    fn rect(low: DVec2, high: DVec2) -> Self {
        Self::Box {
            ends: [low, high],
            radii: [DVec2::ZERO; 4],
            power: 2,
        }
    }

    fn clip(&self) -> ValidatedClip {
        match self {
            Self::Box { ends, radii, power } => {
                let rect = Rect::from_ltrb(ends[0].x, ends[0].y, ends[1].x, ends[1].y);
                let [top_left, top_right, bottom_right, bottom_left] =
                    radii.map(|radius| Radius::new(radius.x, radius.y));
                if *radii == [DVec2::ZERO; 4] {
                    ValidatedClip::rect(rect)
                } else if *power == 2 {
                    ValidatedClip::rrect(RRect::from_rect_and_corners(
                        rect,
                        top_left,
                        top_right,
                        bottom_right,
                        bottom_left,
                    ))
                } else {
                    ValidatedClip::rsuperellipse(RSuperellipse::from_rect_and_corners(
                        rect,
                        top_left,
                        top_right,
                        bottom_right,
                        bottom_left,
                    ))
                }
            }
            Self::Path { contours, even_odd } => {
                let mut path = Path::new();
                for contour in contours {
                    path.move_to(Point::new(contour[0].x, contour[0].y));
                    for at in &contour[1..] {
                        path.line_to(Point::new(at.x, at.y));
                    }
                }
                path.set_fill_type(if *even_odd {
                    PathFillType::EvenOdd
                } else {
                    PathFillType::NonZero
                });
                ValidatedClip::path(&path, MAX_PATH_COMMANDS)
            }
        }
        .expect("a finite shape is a clip")
    }

    fn holds(&self, at: DVec2) -> bool {
        match self {
            Self::Box { ends, radii, power } => {
                let [low, high] = *ends;
                let inside = at.cmpge(low).all() && at.cmplt(high).all();
                let corners = [low, dvec2(high.x, low.y), high, dvec2(low.x, high.y)];
                inside
                    && corners.into_iter().zip(*radii).all(|(corner, radius)| {
                        let past = 1.0 - (at - corner).abs() / radius;
                        !past.cmpgt(DVec2::ZERO).all()
                            || past.x.powi(*power) + past.y.powi(*power) <= 1.0
                    })
            }
            Self::Path { contours, even_odd } => {
                let winding: i32 = contours
                    .iter()
                    .flat_map(|contour| {
                        let next = contour.iter().cycle().skip(1);
                        contour.iter().copied().zip(next.copied())
                    })
                    .map(|(from, to)| {
                        let left = (to - from).perp_dot(at - from);
                        i32::from(from.y <= at.y && at.y < to.y && left > 0.0)
                            - i32::from(to.y <= at.y && at.y < from.y && left < 0.0)
                    })
                    .sum();
                if *even_odd {
                    winding & 1 != 0
                } else {
                    winding != 0
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Link {
    shape: Shape,
    to_pixels: DAffine2,
    /// Its inverse.
    to_shape: DAffine2,
    op: ClipOp,
    hard: bool,
}

impl Link {
    fn new(shape: Shape) -> Self {
        Self {
            shape,
            to_pixels: DAffine2::IDENTITY,
            to_shape: DAffine2::IDENTITY,
            op: ClipOp::Intersect,
            hard: false,
        }
    }

    /// Whether the link lets the sample at `at`, of the pixel around `centre`,
    /// through; `None` where an edge passes nearer to it than `near`.
    fn passes(&self, at: DVec2, centre: DVec2, near: f64) -> Option<bool> {
        let at = if self.hard { centre } else { at };
        let passes = |at: DVec2| {
            self.shape.holds(self.to_shape.transform_point2(at)) == (self.op == ClipOp::Intersect)
        };
        let answer = passes(at);
        // An edge that passes inside this square parts its corners.
        let clear = near == 0.0
            || [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .into_iter()
                .all(|(x, y)| passes(at + dvec2(x, y) * near) == answer);
        clear.then_some(answer)
    }
}

/// The mask `links` leave of `extent` pixels, a byte a pixel, and its tiles.
fn resolve(links: &[Link], extent: (u32, u32)) -> (Vec<u8>, MaskTiles) {
    let mut contours = ClipContours::default();
    contours.start(extent, usize::MAX);
    for link in links {
        contours
            .push(&link.shape.clip(), link.to_pixels, link.op, link.hard)
            .expect("a finite link has contours");
    }
    let mut tiles = MaskTiles::default();
    tiles
        .resolve(&contours, extent, usize::MAX)
        .expect("no work is too much");
    (pixels(&tiles, extent), tiles)
}

/// What a device draws of `tiles`. No pixel lies under two.
fn pixels(tiles: &MaskTiles, (width, height): (u32, u32)) -> Vec<u8> {
    let mut mask = vec![None; (width * height) as usize];
    for tile in tiles.tiles() {
        let place = |at: f32, side: u32| (at.midpoint(1.0) * side as f32).round() as u32;
        let [left, top, right, bottom] = tile.ends;
        let columns = place(left, width)..place(right, width);
        for y in place(-top, height)..place(-bottom, height) {
            for x in columns.clone() {
                let coverage = tile.coverage[y as usize % 4].to_le_bytes()[x as usize % 4];
                let pixel = &mut mask[(y * width + x) as usize];
                assert_eq!(
                    pixel.replace(coverage),
                    None,
                    "({x}, {y}) is under two tiles"
                );
            }
        }
    }
    mask.into_iter().map(Option::unwrap_or_default).collect()
}

/// Compares every pixel with the count of its samples, those an edge passes
/// nearer to than `near` counted or not, and answers how many pixels an edge
/// crosses.
fn compare(case: usize, links: &[Link], extent: (u32, u32), near: f64) -> usize {
    let (mask, tiles) = resolve(links, extent);
    let mut partial = 0;
    for (index, read) in mask.into_iter().enumerate() {
        let (x, y) = (index as u32 % extent.0, index as u32 / extent.0);
        let corner = dvec2(f64::from(x), f64::from(y));
        // The samples every link lets through, and those one may.
        let count = |near: f64| {
            let (mut sure, mut open) = (0_u32, 0_u32);
            for sample in 0..64_u32 {
                let at = dvec2(f64::from(sample % 8), f64::from(sample / 8));
                let at = corner + (at + 0.5) / 8.0;
                let mut answers = links.iter().map(|link| link.passes(at, corner + 0.5, near));
                let passes = answers.clone().all(|passes| passes == Some(true));
                sure += u32::from(passes);
                open += u32::from(!passes && answers.all(|passes| passes != Some(false)));
            }
            (sure, sure + open)
        };
        let share = |samples: u32| (samples as f32 / 64.0 * 255.0).round() as u8;
        // Most pixels read their count, and need no closer look.
        let (sure, most) = Some(count(0.0))
            .filter(|(sure, _)| share(*sure) == read)
            .unwrap_or_else(|| count(near));
        assert!(
            (share(sure)..=share(most)).contains(&read),
            "case {case}, pixel ({x}, {y}): {read} for {sure} to {most} samples of {links:?}",
        );
        partial += usize::from(read > 0 && read < 255);
    }
    let covered = mask_is_covered(&tiles, extent);
    if covered {
        assert_eq!(partial, 0, "case {case}: a mask covered whole");
    }
    partial
}

fn mask_is_covered(tiles: &MaskTiles, extent: (u32, u32)) -> bool {
    tiles.cover((extent.0 * extent.1) as usize)
}

/// A fixed linear congruential sequence: the same cases on every run.
struct Sequence(u64);

impl Sequence {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f64 / (1_u64 << 24) as f64
    }

    fn within(&mut self, low: f64, high: f64) -> f64 {
        low + self.unit() * (high - low)
    }

    fn below(&mut self, count: u32) -> u32 {
        (self.unit() * f64::from(count)) as u32
    }

    fn point(&mut self, low: f64, high: f64) -> DVec2 {
        dvec2(self.within(low, high), self.within(low, high))
    }

    /// Any affine map a clip may stand under: turned, sheared, flipped and
    /// scaled, about the middle of the mask.
    fn map(&mut self) -> DAffine2 {
        let shift = DAffine2::from_translation(self.point(-8.0, 8.0));
        let linear = match self.below(4) {
            0 => DAffine2::IDENTITY,
            1 => DAffine2::from_scale(self.point(0.4, 2.0) * dvec2(1.0, -1.0)),
            _ => {
                DAffine2::from_angle(self.within(0.0, 6.3))
                    * DAffine2::from_scale(self.point(0.4, 2.0))
                    * DAffine2::from_cols_array(&[1.0, 0.0, self.within(-0.5, 0.5), 1.0, 0.0, 0.0])
            }
        };
        let middle = DAffine2::from_translation(dvec2(16.0, 14.0));
        shift * middle * linear * middle.inverse()
    }

    fn contour(&mut self) -> Vec<DVec2> {
        let points = 3 + self.below(14);
        // Whole coordinates put vertices and edges on one another.
        let whole = self.below(3) == 0;
        (0..points)
            .map(|_| {
                let at = self.point(-12.0, 44.0);
                if whole { at.round() } else { at }
            })
            .collect()
    }

    /// The radii along two facing sides `length` long, pairs `(0, 1)` and
    /// `(2, 3)` on one side each: zero or up to the whole side, two that share
    /// one no longer than it together.
    fn radii(&mut self, length: f64) -> [f64; 4] {
        let [near, far] = [self.unit(), self.unit()];
        [near, 1.0 - near, far, 1.0 - far]
            .map(|share| share * length * self.within(-0.2, 1.0).max(0.0))
    }

    fn shape(&mut self) -> Shape {
        let kind = self.below(4);
        if kind == 0 {
            return Shape::Path {
                contours: (0..=self.below(3)).map(|_| self.contour()).collect(),
                even_odd: self.below(2) == 0,
            };
        }
        let low = self.point(-6.0, 14.0);
        let size = self.point(3.0, 40.0);
        if kind == 1 {
            return Shape::rect(low, low + size);
        }
        let across = self.radii(size.x);
        let [top_left, bottom_left, top_right, bottom_right] = self.radii(size.y);
        Shape::Box {
            ends: [low, low + size],
            radii: [
                dvec2(across[0], top_left),
                dvec2(across[1], top_right),
                dvec2(across[2], bottom_right),
                dvec2(across[3], bottom_left),
            ],
            power: if kind == 2 { 2 } else { 4 },
        }
    }

    /// One to three links of any kind, every link hard in each seventh case.
    /// Each tenth case is inside 40 links that hold the mask whole, each
    /// eleventh has a contour of 70 edges across a few tiles, and each
    /// thirteenth one that lies inside eight others, which wind around the
    /// whole mask.
    fn links(&mut self, case: usize) -> Vec<Link> {
        let around = if case % 10 == 9 { 40 } else { 0 };
        let whole = Shape::rect(DVec2::splat(-1e4), DVec2::splat(1e4));
        let mut links = vec![Link::new(whole); around];
        let crowded = case % 11 == 10;
        if crowded || case % 13 == 12 {
            let square = [(-1e4, -1e4), (1e4, -1e4), (1e4, 1e4), (-1e4, 1e4)];
            let mut contours = Vec::new();
            if crowded {
                contours.push((0..70).map(|_| self.point(3.0, 13.0)).collect());
            } else {
                contours.resize(8, square.map(DVec2::from).to_vec());
                contours.push(self.contour());
            }
            links.push(Link::new(Shape::Path {
                contours,
                even_odd: false,
            }));
        }
        for _ in 0..=self.below(3) {
            let to_pixels = self.map();
            links.push(Link {
                shape: self.shape(),
                to_pixels,
                to_shape: to_pixels.inverse(),
                op: if self.below(3) == 0 {
                    ClipOp::Difference
                } else {
                    ClipOp::Intersect
                },
                hard: case % 7 == 6 || self.below(4) == 0,
            });
        }
        links
    }

    /// Rectangles and paths whose edges and vertices lie on samples.
    fn links_on_samples(&mut self) -> Vec<Link> {
        let mut on_sample = |most: f64| (self.within(0.0, most) * 8.0).floor() / 8.0 + 0.0625;
        let mut links = Vec::new();
        for _ in 0..=on_sample(2.0) as usize {
            let shape = if on_sample(1.0) < 0.5 {
                let low = dvec2(on_sample(8.0), on_sample(8.0));
                Shape::rect(low, dvec2(on_sample(12.0), on_sample(8.0)) + 10.0)
            } else {
                // Level and upright edges in turn.
                let corners: Vec<_> = (0..2 + on_sample(4.0) as usize)
                    .map(|_| dvec2(on_sample(24.0), on_sample(20.0)))
                    .collect();
                let next = corners.iter().cycle().skip(1);
                let contour = corners
                    .iter()
                    .zip(next)
                    .flat_map(|(at, next)| [*at, dvec2(next.x, at.y)])
                    .collect();
                Shape::Path {
                    contours: vec![contour],
                    even_odd: on_sample(1.0) < 0.5,
                }
            };
            let op = if on_sample(3.0) < 1.0 {
                ClipOp::Difference
            } else {
                ClipOp::Intersect
            };
            links.push(Link {
                op,
                ..Link::new(shape)
            });
        }
        links
    }
}

/// Every pixel of a mask holds the share of its samples that every link lets
/// through, whatever was decided for a cell as a whole: over random chains of
/// rectangles, rounded rectangles, superellipses and paths of either fill
/// rule, hard and antialiased, intersected and subtracted, each turned,
/// sheared or scaled. A sample nearer to an edge than a sixty-fourth of a
/// pixel may fall either way, since a curve is straight pieces here.
#[test]
fn a_pixel_of_a_mask_holds_the_share_of_its_samples_that_pass() {
    let mut next = Sequence(0x9e37_79b9_7f4a_7c15);
    let partial: usize = (0..200)
        .map(|case| compare(case, &next.links(case), (27, 22), 1.0 / 64.0))
        .sum();
    assert!(partial > 4000, "{partial} pixels an edge crosses");
}

/// A sample that lies on an edge or a vertex counts for one side of it: the
/// left and top edges of a rectangle hold it and the right and bottom do not,
/// and a contour's edge holds its upper end and not its lower.
#[test]
fn a_sample_on_an_edge_counts_for_one_side_of_it() {
    let mut next = Sequence(0x2545_f491_4f6c_dd1d);
    let partial: usize = (0..200)
        .map(|case| compare(case, &next.links_on_samples(), (24, 20), 0.0))
        .sum();
    assert!(partial > 4000, "{partial} pixels an edge crosses");
}

/// A quadratic and a cubic curve cut a mask as a thousand straight pieces of
/// them do, whether the mask holds the curve or a part of it: no pixel is off
/// by more than one line of its samples, and fewer than one in five of those
/// a curve crosses are off at all.
#[test]
fn a_curve_cuts_a_mask_as_its_points_do() {
    let extent = (40, 32);
    let mut next = Sequence(0x9e37_79b9_7f4a_7c15);
    let (mut crossed, mut apart) = (0, 0);
    for case in 0..60 {
        let cubic = case % 2 == 0;
        let point = |at: DVec2| Point::new(at.x, at.y);
        let mut path = Path::new();
        let mut from = next.point(-30.0, 70.0);
        path.move_to(point(from));
        let mut straight = vec![from];
        for _ in 0..3 {
            let [a, b, to] = std::array::from_fn(|_| next.point(-30.0, 70.0));
            if cubic {
                path.cubic_to(point(a), point(b), point(to));
            } else {
                path.quadratic_bezier_to(point(a), point(to));
            }
            straight.extend((1..=1000).map(|step| {
                let t = f64::from(step) / 1000.0;
                let halfway = |points: &[DVec2]| -> Vec<DVec2> {
                    points
                        .windows(2)
                        .map(|two| two[0].lerp(two[1], t))
                        .collect()
                };
                let mut hull = if cubic {
                    vec![from, a, b, to]
                } else {
                    vec![from, a, to]
                };
                while hull.len() > 1 {
                    hull = halfway(&hull);
                }
                hull[0]
            }));
            from = to;
        }
        let mask = |clip: &ValidatedClip| {
            let mut contours = ClipContours::default();
            contours.start(extent, usize::MAX);
            contours
                .push(clip, DAffine2::IDENTITY, ClipOp::Intersect, false)
                .expect("a finite link has contours");
            let mut tiles = MaskTiles::default();
            tiles
                .resolve(&contours, extent, usize::MAX)
                .expect("no work is too much");
            pixels(&tiles, extent)
        };
        let curve = ValidatedClip::path(&path, MAX_PATH_COMMANDS).expect("a finite path");
        let straight = Shape::Path {
            contours: vec![straight],
            even_odd: false,
        };
        let (curved, straight) = (mask(&curve), mask(&straight.clip()));
        for (at, (curved, straight)) in curved.into_iter().zip(straight).enumerate() {
            let off = curved.abs_diff(straight);
            assert!(
                off <= 32,
                "case {case}, pixel {at}: {curved} for {straight}"
            );
            crossed += usize::from(straight > 0 && straight < 255);
            apart += usize::from(off > 0);
        }
    }
    assert!(crossed > 4000, "{crossed} pixels a curve crosses");
    assert!(apart * 5 < crossed, "{apart} of {crossed} pixels are off");
}

/// An edge whose far end lies any distance away crosses the mask where a
/// nearer one does, and a point too far for the products of two coordinates
/// to be finite is refused by its type, as one that is no number is.
#[test]
fn an_edge_from_far_away_crosses_a_mask_where_it_should() {
    for (case, far) in [1e3, 1e9, 1e12, 1e15].into_iter().enumerate() {
        for hard in [false, true] {
            let shape = Shape::Path {
                contours: vec![vec![dvec2(-1.0, 2.0), dvec2(far, 2.0), dvec2(-1.0, 10.0)]],
                even_odd: false,
            };
            let link = Link {
                hard,
                ..Link::new(shape)
            };
            compare(case, &[link], (16, 16), 1.0 / 64.0);
        }
    }
    let far = Shape::rect(DVec2::ZERO, DVec2::splat(1e200)).clip();
    for scale in [1.0, f64::NAN] {
        let mut contours = ClipContours::default();
        contours.start((16, 16), usize::MAX);
        let refused = contours.push(
            &far,
            DAffine2::from_scale(DVec2::splat(scale)),
            ClipOp::Intersect,
            false,
        );
        assert!(
            matches!(refused, Err(Error::InvalidGeometry(_))),
            "{scale}: {refused:?}"
        );
    }
}

/// A device draws each tile over the pixels it was worked out for.
#[test]
fn a_mask_read_back_holds_the_coverage_of_its_tiles() {
    let Some((device, queue)) = try_test_device_and_queue("clip mask tiles") else {
        return;
    };
    let pipeline = ClipMaskPipeline::default();
    let domain = DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let mut next = Sequence(0x9e37_79b9_7f4a_7c15);
    for (case, extent) in [(35, 30), (1, 1), (64, 3), (301, 211)]
        .into_iter()
        .enumerate()
    {
        let (expected, tiles) = resolve(&next.links(case), extent);
        let mut resources = GpuResources::new(Arc::clone(&domain));
        let mut encoder = FrameEncoder::new(&device, None);
        let mask = pipeline
            .draw(
                PipelineSource::default().ahead(&device),
                &mut resources,
                &mut encoder,
                &tiles,
                extent,
            )
            .expect("a small mask is admitted");
        resources.buffer_pool_mut().finish_belt();
        queue.submit(encoder.finish());
        let read = readback_texels(&device, &queue, mask.texture(), extent.0, extent.1, 1);
        assert!(read == expected, "case {case} of {extent:?} pixels");
    }
}

/// The work of a mask follows the length of its contours: twice as long and
/// four times the pixels take twice the work. An edge beside the mask is
/// looked at once and not in every cell. A frame's allowance refuses a chain
/// on the way, before it is all laid out or looked at.
#[test]
fn the_work_of_a_mask_follows_its_contours() {
    let work = |side: u32| {
        let size = f64::from(side);
        let link = Link::new(Shape::Box {
            ends: [DVec2::splat(0.5), DVec2::splat(size - 0.5)],
            radii: [DVec2::splat(size / 4.0); 4],
            power: 2,
        });
        let (_, tiles) = resolve(&[link], (side, side));
        (tiles.work(), tiles.tiles().len())
    };
    let (small, large) = (work(512), work(1024));
    assert!(large.0 * 10 < small.0 * 24, "{small:?} to {large:?}");
    assert!(large.1 * 10 < small.1 * 24, "{small:?} to {large:?}");

    let laid_out = |contours: Vec<Vec<DVec2>>, most: usize| {
        let shape = Shape::Path {
            contours,
            even_odd: true,
        };
        let mut contours = ClipContours::default();
        contours.start((512, 512), most);
        contours
            .push(&shape.clip(), DAffine2::IDENTITY, ClipOp::Intersect, false)
            .map(|()| contours)
    };
    // The teeth of a saw to the right of the mask, its back to the left, and a
    // hole in the mask, whose cells have the teeth to their right as well.
    let mut saw: Vec<_> = (0..1000)
        .map(|at| dvec2(520.0 + f64::from(at % 2) * 9.0, f64::from(at) * 0.6 - 20.0))
        .collect();
    saw.extend([dvec2(-20.0, 579.4), dvec2(-20.0, -20.0)]);
    let hole = [
        (100.0, 100.0),
        (108.0, 100.0),
        (108.0, 108.0),
        (100.0, 108.0),
    ];
    let saw = laid_out(vec![saw, hole.map(DVec2::from).to_vec()], usize::MAX)
        .expect("no work is too much");
    let mut tiles = MaskTiles::default();
    tiles
        .resolve(&saw, (512, 512), usize::MAX)
        .expect("no work is too much");
    let within = tiles.work() - saw.work() - saw.edges().len();
    assert!(within < 1000, "{within} for a hole of four edges");

    let star: Vec<_> = (0..400)
        .map(|at| 256.0 + DVec2::from_angle(f64::from(at) * 2.9) * 250.0)
        .collect();
    let edges = laid_out(vec![star.clone()], usize::MAX)
        .expect("no work is too much")
        .work();
    for (most, name) in [(edges / 2, "laid out"), (edges + 1000, "looked at")] {
        let refused = laid_out(vec![star.clone()], most)
            .and_then(|contours| tiles.resolve(&contours, (512, 512), most));
        assert!(
            matches!(
                refused,
                Err(Error::PreparedResourceLimit { limit, requested, .. })
                    if limit == most && requested < most + 1000
            ),
            "{name}: {refused:?}"
        );
    }
}

/// Many curves in one tile are near every cell on the way to it, and a cell
/// keeps its edges while its halves are worked out: the edges held at once are
/// bounded, and a mask that would hold more is refused before it takes them.
///
/// Red-check: leave out `Cutter::hold`, and seventeen halvings hold two
/// million edges each.
/// ```diff
/// src/replay/clip_mask/tiles.rs
/// -        if requested > HELD_EDGES {
/// +        if false {
/// ```
#[test]
fn a_mask_holds_a_bounded_number_of_edges() {
    let mut knot = Path::new();
    knot.move_to(Point::new(1001.0, 1001.0));
    for _ in 0..MAX_PATH_COMMANDS - 1 {
        knot.cubic_to(
            Point::new(1004.0, 1003.0),
            Point::new(1000.0, 1004.0),
            Point::new(1002.0, 1001.0),
        );
    }
    let mut contours = ClipContours::default();
    contours.start((1024, 1024), 1 << 26);
    contours
        .push(
            &ValidatedClip::path(&knot, MAX_PATH_COMMANDS).expect("a finite path"),
            DAffine2::IDENTITY,
            ClipOp::Intersect,
            false,
        )
        .expect("half of a frame's work");
    assert!(contours.edges().len() > 1 << 20, "a knot of many edges");
    let mut tiles = MaskTiles::default();
    let refused = tiles.resolve(&contours, (1024, 1024), 1 << 26);
    assert!(
        matches!(
            refused,
            Err(Error::PreparedResourceLimit {
                resource: "clip mask edges",
                ..
            })
        ),
        "{refused:?}"
    );
    assert!(
        tiles.capacity() < (1 << 22) + 1000,
        "{} edges held",
        tiles.capacity()
    );
}

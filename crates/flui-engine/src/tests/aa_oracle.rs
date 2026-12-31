//! The analytic coverage of a shape, and the readbacks of rectangles and
//! concentric borders held to it.
//!
//! The oracle supersamples an analytic inside-test at 8×8 positions of a pixel
//! (`ORACLE_GRID`), so it is accurate to 1/64 of a pixel's coverage. It shares
//! no code with the shaders: a band of theirs that is too wide, shifted or lost
//! shows against it. `path_coverage_readback` holds the tiles of a path to the
//! same function.

// ── CPU oracle (no GPU needed) ────────────────────────────────────────────────

/// Number of sub-samples per pixel axis for the analytic-coverage oracle.
const ORACLE_GRID: usize = 8;

/// Analytic inside-test for an axis-aligned rect centered at origin with
/// half-extents `(half_w, half_h)`.
fn inside_rect(px: f32, py: f32, half_w: f32, half_h: f32) -> bool {
    px.abs() <= half_w && py.abs() <= half_h
}

/// Analytic inside-test for a rotated rect.
///
/// `angle_rad` rotates the shape CW (screen coordinates, Y-down). The test
/// maps the query point into the shape's local frame and delegates to
/// `inside_rect`.
fn inside_rotated_rect(px: f32, py: f32, half_w: f32, half_h: f32, angle_rad: f32) -> bool {
    // Inverse rotation: rotate the query point by -angle into local frame.
    let cos_a = angle_rad.cos();
    let sin_a = angle_rad.sin();
    let local_x = cos_a * px + sin_a * py;
    let local_y = -sin_a * px + cos_a * py;
    inside_rect(local_x, local_y, half_w, half_h)
}

/// Compute analytic fractional pixel coverage for a shape at pixel center
/// `(pixel_x, pixel_y)`, by supersampling at `ORACLE_GRID × ORACLE_GRID`
/// sub-positions within the pixel.
///
/// `inside_fn` returns `true` when the sample point is inside the shape.
pub(super) fn analytic_coverage(
    pixel_x: f32,
    pixel_y: f32,
    inside_fn: impl Fn(f32, f32) -> bool,
) -> f32 {
    let n = ORACLE_GRID as f32;
    let mut inside_count = 0u32;
    for row in 0..ORACLE_GRID {
        for col in 0..ORACLE_GRID {
            // Sub-pixel offset within [-0.5, 0.5] × [-0.5, 0.5].
            let dx = (col as f32 + 0.5) / n - 0.5;
            let dy = (row as f32 + 0.5) / n - 0.5;
            if inside_fn(pixel_x + dx, pixel_y + dy) {
                inside_count += 1;
            }
        }
    }
    inside_count as f32 / (n * n)
}

// ── GPU readback tests ─────────────────────────────────────────────────────────

// All intentional: pixel-coordinate and alpha-value casts (f32 → u8 / usize)
// are clamped or derived from fixed [0,1] oracle values; sign loss is impossible
// (oracle returns non-negative; pixel coords are positive screen positions).
#[cfg(all(test, feature = "testing"))]
mod gpu_tests {
    use std::f32::consts::PI;
    use std::sync::Arc;

    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;
    use flui_painting::styling::Color;

    use crate::painter::FramePainter;

    use super::{analytic_coverage, inside_rect, inside_rotated_rect};

    // ── Harness constants ─────────────────────────────────────────────────────

    // 128×128: large enough that a rotated rect boundary has many pixels to
    // sample and small enough for fast DX12 readback. Matches the ≥64px
    // minimum to avoid DX12 small-texture copy artifacts.
    const SURFACE_WIDTH: u32 = 128;
    const SURFACE_HEIGHT: u32 = 128;
    const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    // Calibrated tolerance: 30/255 ≈ 11.8% of the [0,255] alpha range.
    //
    // This tolerance is designed to:
    // - PASS: fwidth-based SDF AA (actual vs oracle within ~10% due to the
    //   smoothstep width equalling 1×fwidth ≈ 1 device-px, which rounds
    //   slightly differently from 8×8 grid supersampling).
    // - FAIL: hard-aliased edges (alpha ∈ {0, 255}; boundary oracle ≈ 128 →
    //   diff ≈ 128, over four times the tolerance).
    const CALIBRATION_TOLERANCE_U8: u8 = 30;

    // ── Harness helpers ───────────────────────────────────────────────────────

    fn acquire_test_device_and_queue() -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        crate::tests::support::test_device_and_queue("AA Oracle Test Device")
    }

    fn create_render_surface(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
        crate::tests::support::create_target(
            device,
            "AA Oracle Test Surface",
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
            SURFACE_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
        )
    }

    fn clear_surface(device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView) {
        crate::tests::support::clear_target(device, queue, view, wgpu::Color::TRANSPARENT);
    }

    /// Read all pixels from a texture and return RGBA bytes (row-major).
    fn readback_pixels(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) -> Vec<[u8; 4]> {
        crate::tests::support::readback_pixels(
            device,
            queue,
            texture,
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
        )
    }

    fn build_painter(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> FramePainter {
        FramePainter::with_shared_device(
            device,
            queue,
            SURFACE_FORMAT,
            (SURFACE_WIDTH, SURFACE_HEIGHT),
        )
    }

    /// Identify the boundary band of pixels: those that have partial coverage
    /// according to the analytic oracle (0 < coverage < 1).
    fn boundary_pixel_indices(inside_fn: impl Fn(f32, f32) -> bool) -> Vec<(usize, f32)> {
        let mut boundary = Vec::new();
        for row in 0..SURFACE_HEIGHT {
            for col in 0..SURFACE_WIDTH {
                // Pixel center in device coordinates.
                let cx = col as f32 + 0.5;
                let cy = row as f32 + 0.5;
                let coverage = analytic_coverage(cx, cy, &inside_fn);
                if coverage > 0.0 && coverage < 1.0 {
                    let idx = row as usize * SURFACE_WIDTH as usize + col as usize;
                    boundary.push((idx, coverage));
                }
            }
        }
        boundary
    }

    // ── A rotated rectangle ───────────────────────────────────────────────────

    /// A rectangle turned by 30° covers its boundary pixels as the oracle says,
    /// within the tolerance: it is drawn as an affine instance, whose shader
    /// evaluates the distance in the rectangle's own space. Drawn as triangles
    /// at one sample its edges are full or empty, and the comparison fails.
    #[test]
    fn a_rotated_rect_matches_the_area_oracle() {
        let (device, queue) = acquire_test_device_and_queue();
        let (surface_texture, surface_view) = create_render_surface(&device);
        clear_surface(&device, &queue, &surface_view);

        let angle = PI / 6.0; // 30°
        let half_w = 35.0_f32;
        let half_h = 18.0_f32;
        let cx = SURFACE_WIDTH as f32 / 2.0;
        let cy = SURFACE_HEIGHT as f32 / 2.0;

        // The rect in local space (centered at origin). The painter will rotate
        // it by applying a rotation transform before drawing.
        let local_rect = Rect::from_ltrb(
            f64::from(-half_w),
            f64::from(-half_h),
            f64::from(half_w),
            f64::from(half_h),
        );

        let mut painter = build_painter(Arc::clone(&device), Arc::clone(&queue));
        // Translate to center, then rotate.
        painter.translate(flui_foundation::geometry::Offset::new(
            f64::from(cx),
            f64::from(cy),
        ));
        painter.rotate(angle);
        painter.draw_rect(local_rect, &Paint::fill(Color::WHITE));

        let mut encoder =
            crate::device::encoder::FrameEncoder::new(&device, Some("Rotated Rect Encoder"));
        painter
            .render(
                crate::device::RenderTarget::sampleable(&surface_view, &surface_texture),
                &mut encoder,
            )
            .expect("painter.render must succeed");
        queue.submit(encoder.finish());

        let pixels = readback_pixels(&device, &queue, &surface_texture);

        // Oracle uses the same angle and half-extents, centered at (cx, cy).
        let boundary = boundary_pixel_indices(|px, py| {
            inside_rotated_rect(px - cx, py - cy, half_w, half_h, angle)
        });

        assert!(
            boundary.len() >= 8,
            "fewer than 8 boundary pixels found ({}) — shape may be off-screen or oracle broken",
            boundary.len()
        );

        // SDF rendering rounds sharp convex corners over the ~1px AA band: the
        // distance field beyond a convex vertex is radial, so `sdBox` (radius 0)
        // produces a rounded falloff at each corner. This is inherent to the
        // SDF/fwidth AA model and is the SAME behavior as the existing
        // axis-aligned SDF rect primitives. The 8×8 box-supersample oracle models
        // a mathematically-sharp corner, so the two LEGITIMATELY diverge within
        // ~AA-width of each corner vertex. We therefore validate EDGE AA against
        // the oracle (the actual quality claim) and SEPARATELY assert the corners
        // are anti-aliased (rounded), not hard-aliased — never silently skipped.
        let (sin, cos) = angle.sin_cos();
        let corners_dev: [(f32, f32); 4] = [
            (-half_w, -half_h),
            (half_w, -half_h),
            (half_w, half_h),
            (-half_w, half_h),
        ]
        .map(|(lx, ly)| (cx + lx * cos - ly * sin, cy + lx * sin + ly * cos));
        // ~AA band (≈1px) + sub-pixel corner rounding, with margin.
        let corner_radius_sq = 3.0_f32 * 3.0;
        let near_corner = |px: f32, py: f32| {
            corners_dev.iter().any(|(qx, qy)| {
                let dx = px - qx;
                let dy = py - qy;
                dx * dx + dy * dy <= corner_radius_sq
            })
        };

        let mut edge_failed = 0usize;
        let mut edge_total = 0usize;
        let mut corner_total = 0usize;
        let mut corner_partial = 0usize; // corner pixels that are AA'd (partial alpha)
        for (pixel_idx, oracle_coverage) in &boundary {
            let col = (*pixel_idx % SURFACE_WIDTH as usize) as f32 + 0.5;
            let row = (*pixel_idx / SURFACE_WIDTH as usize) as f32 + 0.5;
            let readback_alpha = pixels[*pixel_idx][3];
            if near_corner(col, row) {
                corner_total += 1;
                if readback_alpha > 0 && readback_alpha < 255 {
                    corner_partial += 1;
                }
                continue;
            }
            edge_total += 1;
            let oracle_alpha = (oracle_coverage * 255.0).round() as u8;
            let diff = (i16::from(readback_alpha) - i16::from(oracle_alpha)).unsigned_abs() as u8;
            if diff > CALIBRATION_TOLERANCE_U8 {
                edge_failed += 1;
            }
        }

        // Guard against the corner exclusion swallowing the boundary: corner-band
        // pixels must remain a minority. If this trips, the exclusion radius is
        // masking a real edge problem.
        assert!(
            corner_total * 2 < boundary.len(),
            "corner-band exclusion too large ({corner_total}/{} boundary) — \
             would mask edge AA defects",
            boundary.len()
        );

        let max_edge_failures = (edge_total as f32 * 0.05).ceil() as usize;
        assert!(
            edge_failed <= max_edge_failures,
            "{edge_failed}/{edge_total} rotated-rect EDGE boundary pixels exceed \
             oracle tolerance {CALIBRATION_TOLERANCE_U8} (corner-band excluded: {corner_total}). \
             Edge AA does not match analytic coverage — affine reroute or fwidth AA is wrong."
        );

        // Corners must be SDF-rounded (anti-aliased), not hard-aliased: most
        // corner-band pixels carry partial alpha. A hard-aliased renderer would
        // have them all at 0/255.
        assert!(
            corner_total == 0 || corner_partial * 2 >= corner_total,
            "only {corner_partial}/{corner_total} corner-band pixels are \
             anti-aliased (partial alpha) — corners look hard-aliased, not SDF-rounded."
        );

        // Also assert that interior pixels are fully opaque.
        // Sample a point 10px inside the rotated rect.
        let interior_col = (cx + 0.0).round() as usize;
        let interior_row = (cy + 0.0).round() as usize;
        let interior_idx = interior_row * SURFACE_WIDTH as usize + interior_col;
        assert!(
            pixels[interior_idx][3] > 200,
            "interior pixel must be nearly opaque; got alpha={}",
            pixels[interior_idx][3]
        );
    }

    // ── A box under a map that is not conformal ─────────────────────────────

    /// A box under a skew, or stretched along one axis, covers of no pixel more than either pair
    /// of its sides leaves of it: beside a corner the side nearest in the box's own units may lie
    /// farther on the screen than the other, and a pixel measured to it alone is drawn whole.
    /// Away from its corners it covers what the one side there leaves.
    ///
    /// Red-check: take `side_coverage` out of `subpixelCoverage`
    /// (`include/sdf.wgsl`).
    /// ```diff
    /// src/shaders/include/sdf.wgsl
    /// -    let grown = min(coverage, shape.side_coverage) * shape.scale;
    /// +    let grown = coverage * shape.scale;
    /// ```
    #[test]
    fn a_skewed_or_stretched_box_keeps_the_edge_of_both_sides_at_its_corners() {
        use flui_foundation::geometry::{Matrix4, Offset, RRect, RSuperellipse, Radius};
        use flui_painting::paint::{Shader, TileMode};

        /// Of half a unit, where they are not square.
        enum Corners {
            Square,
            Round,
            Squircle,
        }
        /// Beside a side the oracle counts whole rows of its samples, an eighth of the pixel
        /// each, so what a pixel lacks is held to twice the tolerance.
        const LACK_TOLERANCE_U8: u8 = 2 * CALIBRATION_TOLERANCE_U8;

        let (device, queue) = acquire_test_device_and_queue();
        let half = (12.0_f32, 10.0_f32);
        // The columns of the map and the box's centre on the screen. Each is turned or skewed: an
        // upright box is fitted to whole pixels (ADR-0425) and has no edge to share.
        let maps = [
            ("skew", [1.0_f32, 0.0, 2.0, 1.0], (62.0_f32, 64.0_f32)),
            ("skew and tilt", [1.0, 0.4, 1.5, 1.0], (61.3, 62.6)),
            (
                "stretch and turn",
                [3.94, 0.695, -0.174, 0.985],
                (64.2, 64.4),
            ),
            (
                "turn and stretch",
                [0.985, 0.174, -0.695, 3.94],
                (64.4, 63.8),
            ),
        ];
        let white = Paint::fill(Color::WHITE);
        let gradient = white.clone().with_shader(Shader::linear_gradient(
            Offset::new(-1.0, 0.0),
            Offset::new(1.0, 0.0),
            [Color::WHITE, Color::WHITE],
            TileMode::Clamp,
        ));
        for (map, [a, b, c, d], (cx, cy)) in maps {
            let determinant = a * d - b * c;
            // What the sides across the box, then those down it, leave of a pixel.
            let between = |x: f32, y: f32, sides: (f32, f32)| {
                let (x, y) = (x - cx, y - cy);
                let across = (d * x - c * y) / determinant;
                let down = (a * y - b * x) / determinant;
                inside_rect(across, down, sides.0, sides.1)
            };
            let bounds: Vec<(u8, bool)> = (0..SURFACE_WIDTH * SURFACE_HEIGHT)
                .map(|index| {
                    let x = (index % SURFACE_WIDTH) as f32 + 0.5;
                    let y = (index / SURFACE_WIDTH) as f32 + 0.5;
                    let across = analytic_coverage(x, y, |x, y| between(x, y, (half.0, f32::MAX)));
                    let down = analytic_coverage(x, y, |x, y| between(x, y, (f32::MAX, half.1)));
                    let is_beside_a_corner = across < 1.0 && down < 1.0;
                    ((across.min(down) * 255.0).round() as u8, is_beside_a_corner)
                })
                .collect();
            for (kind, paint, corners) in [
                ("a colour", &white, Corners::Square),
                ("a gradient", &gradient, Corners::Square),
                ("small round corners", &white, Corners::Round),
                ("a squircle", &white, Corners::Squircle),
            ] {
                let (surface, view) = create_render_surface(&device);
                clear_surface(&device, &queue, &view);
                let mut painter = build_painter(Arc::clone(&device), Arc::clone(&queue));
                let mut matrix = Matrix4::IDENTITY;
                [matrix.m[0], matrix.m[1], matrix.m[4], matrix.m[5]] = [a, b, c, d].map(f64::from);
                [matrix.m[12], matrix.m[13]] = [cx, cy].map(f64::from);
                painter.transform(&matrix);
                let rect = Rect::from_ltrb(
                    f64::from(-half.0),
                    f64::from(-half.1),
                    f64::from(half.0),
                    f64::from(half.1),
                );
                match corners {
                    Corners::Square => painter.draw_rect(rect, paint),
                    Corners::Round => painter.draw_rrect(
                        RRect::from_rect_and_radius(rect, Radius::circular(0.5)),
                        paint,
                    ),
                    Corners::Squircle => painter
                        .draw_rsuperellipse(RSuperellipse::from_rect_circular(rect, 0.5), paint),
                }
                let mut encoder =
                    crate::device::encoder::FrameEncoder::new(&device, Some("Mapped Box"));
                painter
                    .render(
                        crate::device::RenderTarget::sampleable(&view, &surface),
                        &mut encoder,
                    )
                    .expect("painter.render must succeed");
                queue.submit(encoder.finish());

                let pixels = readback_pixels(&device, &queue, &surface);
                let middle = (cy as u32 * SURFACE_WIDTH + cx as u32) as usize;
                assert_eq!(pixels[middle][3], 255, "{kind} under a {map} is drawn");
                for (index, (pixel, &(bound, is_beside_a_corner))) in
                    pixels.iter().zip(&bounds).enumerate()
                {
                    let drawn = pixel[3];
                    assert!(
                        drawn <= bound.saturating_add(CALIBRATION_TOLERANCE_U8),
                        "{kind} under a {map}, pixel ({}, {}): {drawn} of 255 drawn, {bound} at most",
                        index % SURFACE_WIDTH as usize,
                        index / SURFACE_WIDTH as usize,
                    );
                    assert!(
                        !matches!(corners, Corners::Square)
                            || is_beside_a_corner
                            || drawn >= bound.saturating_sub(LACK_TOLERANCE_U8),
                        "{kind} under a {map}, pixel ({}, {}): {drawn} of 255 drawn, {bound} covered",
                        index % SURFACE_WIDTH as usize,
                        index / SURFACE_WIDTH as usize,
                    );
                }
            }
        }
    }

    // ── Pixel-aligned rects cover their corner pixels fully ──────────────────

    /// A rect whose edges lie on pixel boundaries covers every pixel inside it
    /// fully and none outside, wherever its corners fall in the 2×2 fragment
    /// quads. The AA band is measured through the local position's derivatives,
    /// not the distance's: the distance creases inside each corner, and a
    /// driver with fine derivatives (lavapipe, llvmpipe) reads a √2
    /// slope of the distance there, which leaves a corner pixel at 240 of 255.
    #[test]
    fn pixel_aligned_rects_cover_their_corner_pixels() {
        let (device, queue) = acquire_test_device_and_queue();
        let (surface_texture, surface_view) = create_render_surface(&device);
        clear_surface(&device, &queue, &surface_view);

        // Even and odd origins and sizes put each corner in every quad position.
        let rects: [(u32, u32, u32, u32); 5] = [
            (1, 1, 2, 2),
            (8, 8, 4, 4),
            (17, 16, 3, 5),
            (24, 25, 1, 1),
            (33, 33, 6, 3),
        ];
        let mut painter = build_painter(Arc::clone(&device), Arc::clone(&queue));
        for &(x, y, w, h) in &rects {
            painter.draw_rect(
                Rect::from_xywh(f64::from(x), f64::from(y), f64::from(w), f64::from(h)),
                &Paint::fill(Color::WHITE),
            );
        }
        let mut encoder =
            crate::device::encoder::FrameEncoder::new(&device, Some("Pixel-aligned rect encoder"));
        painter
            .render(
                crate::device::RenderTarget::sampleable(&surface_view, &surface_texture),
                &mut encoder,
            )
            .expect("painter.render must succeed");
        queue.submit(encoder.finish());
        let pixels = readback_pixels(&device, &queue, &surface_texture);

        let mut wrong = Vec::new();
        for row in 0..48 {
            for col in 0..48 {
                let inside = rects
                    .iter()
                    .any(|&(x, y, w, h)| (x..x + w).contains(&col) && (y..y + h).contains(&row));
                let alpha = pixels[(row * SURFACE_WIDTH + col) as usize][3];
                if alpha != if inside { 255 } else { 0 } {
                    wrong.push((col, row, alpha));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "pixels with partial or missing coverage: {wrong:?}"
        );
    }

    // ── Concentric bands (ADR-0427 §1) ────────────────────────────────────────

    /// Whether the local point `(x, y)` is inside the rounded box centred at
    /// the origin with half extents `half` and one circular radius `radius`.
    fn inside_rounded_box(x: f32, y: f32, half: (f32, f32), radius: f32) -> bool {
        let (qx, qy) = (x.abs() - half.0 + radius, y.abs() - half.1 + radius);
        if qx > 0.0 && qy > 0.0 {
            qx * qx + qy * qy <= radius * radius
        } else {
            x.abs() <= half.0 && y.abs() <= half.1
        }
    }

    /// One band: the ring between the rounded box `half`, `radius` and the
    /// same box deflated by `width`, as a local inside-test.
    fn inside_band(x: f32, y: f32, half: (f32, f32), radius: f32, width: f32) -> bool {
        inside_rounded_box(x, y, half, radius)
            && !inside_rounded_box(
                x,
                y,
                (half.0 - width, half.1 - width),
                (radius - width).max(0.0),
            )
    }

    /// A band drawn and read back, against the area oracle.
    struct BandReadback {
        /// The oracle's boundary pixels that differ from the readback by more
        /// than the calibration tolerance.
        failed: usize,
        /// The oracle's boundary pixels.
        total: usize,
        pixels: Vec<[u8; 4]>,
    }

    /// Renders what `draw` records and reads it back against the oracle.
    fn band_against_oracle(
        label: &str,
        draw: impl FnOnce(&mut FramePainter),
        device_to_local: impl Fn(f32, f32) -> (f32, f32),
        inside_local: impl Fn(f32, f32) -> bool,
    ) -> BandReadback {
        let (device, queue) = acquire_test_device_and_queue();
        let (surface_texture, surface_view) = create_render_surface(&device);
        clear_surface(&device, &queue, &surface_view);
        let mut painter = build_painter(Arc::clone(&device), Arc::clone(&queue));
        draw(&mut painter);
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, Some(label));
        painter
            .render(
                crate::device::RenderTarget::sampleable(&surface_view, &surface_texture),
                &mut encoder,
            )
            .expect("painter.render must succeed");
        queue.submit(encoder.finish());
        let pixels = readback_pixels(&device, &queue, &surface_texture);
        let boundary = boundary_pixel_indices(|px, py| {
            let (x, y) = device_to_local(px, py);
            inside_local(x, y)
        });
        let failed = boundary
            .iter()
            .filter(|(index, coverage)| {
                let oracle = (coverage * 255.0).round() as u8;
                pixels[*index][3].abs_diff(oracle) > CALIBRATION_TOLERANCE_U8
            })
            .count();
        BandReadback {
            failed,
            total: boundary.len(),
            pixels,
        }
    }

    /// A concentric border, as `BoxDecoration` paints it (a `DRRect` whose
    /// inner shape is the outer one deflated by the width) and as a stroked
    /// rounded rectangle, draws the ring the 8×8 area oracle covers: under a
    /// rotation with a non-uniform scale (the affine route), under a
    /// non-uniform scale on the device grid (the fitted route) and at rest.
    /// The ring's hole stays empty and the middle of the band is opaque, so a
    /// band drawn as a fill or a ring that lost its inner edge fails.
    #[test]
    fn concentric_borders_match_the_area_oracle() {
        use flui_foundation::geometry::{Offset, RRect};

        let half = (32.0_f32, 26.0_f32);
        let (radius, width) = (12.0_f32, 5.0_f32);
        let outer = RRect::from_rect_circular(
            Rect::from_ltrb(
                f64::from(-half.0),
                f64::from(-half.1),
                f64::from(half.0),
                f64::from(half.1),
            ),
            f64::from(radius),
        );
        let inner = outer.inflate(-f64::from(width));
        let paint = Paint::fill(Color::WHITE);

        // The affine route: a rotation and a non-uniform scale.
        let (angle, sx, sy) = (25.0_f32.to_radians(), 1.3_f32, 0.8_f32);
        let (sin, cos) = angle.sin_cos();
        let rotated = |px: f32, py: f32| {
            let (dx, dy) = (px - 64.0, py - 64.0);
            ((cos * dx + sin * dy) / sx, (-sin * dx + cos * dy) / sy)
        };
        // The fitted route: one scale on each axis, every edge on a pixel.
        let (gx, gy) = (1.5_f32, 0.75_f32);
        let grid_half = (32.0_f32, 40.0_f32);
        let grid_width = 4.0_f32;
        let grid_outer =
            RRect::from_rect_circular(Rect::from_ltrb(-32.0, -40.0, 32.0, 40.0), f64::from(radius));
        let scaled = |px: f32, py: f32| ((px - 64.0) / gx, (py - 64.0) / gy);
        // A stroke of 6 centred on the box, so its band is the box inflated
        // by 3 with radii 15, at rest.
        let stroked =
            RRect::from_rect_circular(Rect::from_ltrb(-29.0, -23.0, 29.0, 23.0), f64::from(radius));
        let at_rest = |px: f32, py: f32| (px - 64.0, py - 64.0);

        let cases = [
            (
                "rotated and non-uniformly scaled DRRect",
                band_against_oracle(
                    "rotated band",
                    |painter| {
                        painter.translate(Offset::new(64.0, 64.0));
                        painter.rotate(angle);
                        painter.scale(sx, sy);
                        painter.draw_drrect(outer, inner, &paint);
                    },
                    rotated,
                    |x, y| inside_band(x, y, half, radius, width),
                ),
                (64.0, 64.0),
                (
                    64.0 + cos * (half.0 - width * 0.5) * sx,
                    64.0 + sin * (half.0 - width * 0.5) * sx,
                ),
            ),
            (
                "DRRect under a non-uniform grid scale",
                band_against_oracle(
                    "grid band",
                    |painter| {
                        painter.translate(Offset::new(64.0, 64.0));
                        painter.scale(gx, gy);
                        painter.draw_drrect(
                            grid_outer,
                            grid_outer.inflate(-f64::from(grid_width)),
                            &paint,
                        );
                    },
                    scaled,
                    |x, y| inside_band(x, y, grid_half, radius, grid_width),
                ),
                (64.0, 64.0),
                (64.0 + (grid_half.0 - grid_width * 0.5) * gx, 64.0),
            ),
            (
                "stroked rounded rectangle",
                band_against_oracle(
                    "stroke band",
                    |painter| {
                        painter.translate(Offset::new(64.0, 64.0));
                        painter.draw_rrect(stroked, &Paint::stroke(Color::WHITE, 6.0));
                    },
                    at_rest,
                    |x, y| inside_band(x, y, (32.0, 26.0), radius + 3.0, 6.0),
                ),
                (64.0, 64.0),
                (64.0 + 29.0, 64.0),
            ),
        ];
        for (
            label,
            BandReadback {
                failed,
                total,
                pixels,
            },
            hole,
            band,
        ) in cases
        {
            assert!(total >= 64, "{label}: only {total} boundary pixels");
            let at =
                |(x, y): (f32, f32)| pixels[y as usize * SURFACE_WIDTH as usize + x as usize][3];
            assert_eq!(at(hole), 0, "{label}: the ring's hole is drawn");
            assert!(at(band) > 240, "{label}: the band's middle is {}", at(band));
            assert!(
                failed * 20 <= total,
                "{label}: {failed}/{total} boundary pixels differ from the area oracle by more \
                 than {CALIBRATION_TOLERANCE_U8}"
            );
        }
    }
}

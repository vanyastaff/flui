use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_painting::paint::{Paint, Shader, TileMode};
use flui_painting::styling::{Color, ColorRamp};

use super::{
    GRADIENT_STOP_TABLE_ROWS, GRADIENT_STOPS_PER_SEGMENT, MAX_GRADIENT_STOPS, ShaderGeometry,
};
use crate::error::GeometryError;
use crate::record::batches::{DrawBatcher, RecordTarget, SegmentPool};
use crate::record::budget::RecordingBudget;
use crate::record::command_ir::{DrawItem, DrawSegment};
use crate::record::state_stack::GpuStateStack;

/// The table's rows are the floor every device meets: WebGL2's, which is
/// also the downlevel floor wgpu holds every adapter to.
#[test]
fn the_stop_table_rows_are_every_devices_floor() {
    assert_eq!(
        GRADIENT_STOP_TABLE_ROWS,
        wgpu::Limits::downlevel_webgl2_defaults().max_texture_dimension_2d
    );
    assert!(
        GRADIENT_STOP_TABLE_ROWS <= wgpu::Limits::downlevel_defaults().max_texture_dimension_2d
    );
}

/// 257 gradients of 4096 stops, one past what 2048 rows of the stop texture
/// hold, are recorded into segments whose tables each fit WebGL2's rows, so
/// replay uploads every table; every gradient is recorded and nothing fails.
///
/// Red-check: remove the seal before the draw in `dispatch_shader` and the
/// one segment holds 2056 rows, which `gradient_stop_rows` refuses at 2048.
/// ```diff
/// src/record/batches/gradients/dispatch.rs
///         if held.saturating_add(self.ramp.len()) > GRADIENT_STOPS_PER_SEGMENT {
/// -            target.seal();
/// ```
#[test]
fn a_segment_seals_before_its_stop_table_outgrows_every_device() {
    const DRAWS: usize = 257;
    let colors = (0..MAX_GRADIENT_STOPS).map(|index| {
        if index % 2 == 0 {
            Color::RED
        } else {
            Color::BLUE
        }
    });
    let ramp = ColorRamp::try_even(colors).expect("the ramp has colours");
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
        Offset::ZERO,
        Offset::new(16.0, 0.0),
        ramp,
        TileMode::Clamp,
    ));
    const {
        assert!(
            DRAWS * MAX_GRADIENT_STOPS > GRADIENT_STOPS_PER_SEGMENT,
            "the draws overflow one table"
        );
    }

    let mut segment = Box::new(DrawSegment::new());
    segment.budget = RecordingBudget::new(usize::MAX, usize::MAX);
    let mut order = Vec::new();
    let mut pool = SegmentPool::new();
    let mut ramps = crate::record::ramps::Ramps::default();
    let mut target = RecordTarget {
        segment: &mut segment,
        order: &mut order,
        pool: &mut pool,
        ramps: &mut ramps,
        blends: crate::shaders::keys::BlendSources::Two,
    };
    let state = GpuStateStack::new();
    for _ in 0..DRAWS {
        assert!(DrawBatcher::dispatch_shader(
            &mut target,
            &state,
            Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
            &paint,
            ShaderGeometry::circular([0.0; 4]),
        ));
    }
    assert!(target.segment.recording_result().is_ok());

    let mut segments: Vec<&DrawSegment> = order
        .iter()
        .filter_map(|item| match item {
            DrawItem::Segment(sealed) => Some(&**sealed),
            _ => None,
        })
        .collect();
    segments.push(&segment);
    let webgl2_rows = wgpu::Limits::downlevel_webgl2_defaults().max_texture_dimension_2d;
    for (index, recorded) in segments.iter().enumerate() {
        // The bytes replay uploads (`flush_segment`).
        let bytes = bytemuck::cast_slice::<_, u8>(&recorded.current_gradient_stops).len();
        assert!(
            crate::pipelines::effects::gradient_stop_rows(bytes, webgl2_rows).is_some(),
            "segment {index} holds {bytes} stop bytes, past {webgl2_rows} rows"
        );
    }
    let drawn: usize = segments
        .iter()
        .map(|recorded| recorded.linear_gradient_batch.len())
        .sum();
    assert_eq!(drawn, DRAWS, "every gradient is recorded");
    assert_eq!(segments.len(), 2, "one seal, at the table's last full row");
}

/// A gradient with more stops than a draw may have faults the segment, even over an empty mesh,
/// which draws nothing.
#[cfg(feature = "testing")]
#[test]
fn a_gradient_over_the_stop_limit_is_refused_on_an_empty_mesh() {
    let mut segment = Box::new(DrawSegment::new());
    let mut order = Vec::new();
    let mut pool = SegmentPool::new();
    let mut ramps = crate::record::ramps::Ramps::default();
    let mut target = RecordTarget {
        segment: &mut segment,
        order: &mut order,
        pool: &mut pool,
        ramps: &mut ramps,
        blends: crate::shaders::keys::BlendSources::Two,
    };
    let state = GpuStateStack::new();
    let over_limit = Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
        Offset::ZERO,
        Offset::new(16.0, 0.0),
        ColorRamp::try_even(vec![Color::RED; MAX_GRADIENT_STOPS + 1]).expect("one colour repeated"),
        TileMode::Clamp,
    ));
    assert!(DrawBatcher::dispatch_shader(
        &mut target,
        &state,
        Rect::ZERO,
        &over_limit,
        ShaderGeometry::Mesh {
            positions: &[],
            indices: &[],
        },
    ));
    assert!(matches!(
        target.segment.recording_result(),
        Err(crate::Error::PreparedResourceLimit { .. })
    ));
}

/// A gradient or a colour whose numbers a shader could not read faults the segment with what
/// failed, records nothing, and leaves no colour in its place.
#[test]
fn a_gradient_no_shader_could_read_is_refused_by_what_fails() {
    let ramp = || ColorRamp::try_even([Color::RED, Color::BLUE]).expect("two colours");
    let linear = |to: f64| {
        Shader::linear_gradient(Offset::ZERO, Offset::new(to, 0.0), ramp(), TileMode::Clamp)
    };
    let radial = |center: f64, radius: f64| Shader::RadialGradient {
        center: Offset::new(center, 0.0),
        radius,
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
        focal: None,
        focal_radius: None,
    };
    // Two circles of one radius whose centres are `apart`.
    let beside = |apart: f64| Shader::RadialGradient {
        center: Offset::new(8.0, 0.0),
        radius: 4.0,
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
        focal: Some(Offset::new(8.0 + apart, 0.0)),
        focal_radius: Some(1.0),
    };
    let sweep = |center: f64, start_angle: f64, end_angle: f64| Shader::SweepGradient {
        center: Offset::new(center, 0.0),
        start_angle,
        end_angle,
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
    };
    let solid = || Shader::Solid { color: Color::RED };
    let non_finite = |context| GeometryError::NonFinite { context };
    let unrepresentable = |context| GeometryError::Unrepresentable { context };
    let small = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
    let wide = Rect::from_xywh(0.0, 0.0, 1e300, 16.0);
    let far = Rect::from_xywh(1e30, 0.0, 1e30, 16.0);
    let long = Rect::from_xywh(0.0, 0.0, 1e37, 16.0);
    let thin = Rect::from_xywh(0.0, 0.0, 1e-50, 16.0);

    for (shader, bounds, scale, refusal) in [
        (
            linear(f64::INFINITY),
            small,
            1.0,
            non_finite("gradient projection"),
        ),
        (
            linear(1e46),
            small,
            1.0,
            unrepresentable("gradient projection"),
        ),
        (linear(16.0), wide, 1.0, unrepresentable("gradient payload")),
        (solid(), wide, 1.0, unrepresentable("gradient payload")),
        (solid(), thin, 1.0, unrepresentable("gradient payload")),
        (
            linear(0.02),
            long,
            1.0,
            unrepresentable("gradient projection arithmetic"),
        ),
        (
            radial(0.0, 1e-50),
            small,
            1.0,
            unrepresentable("radial normalization"),
        ),
        (
            beside(1e-12),
            small,
            1.0,
            unrepresentable("radial equation"),
        ),
        (
            sweep(0.0, 1.0, 1.0 + 1e-12),
            small,
            1.0,
            unrepresentable("gradient angle span"),
        ),
        (
            radial(0.0, f64::NAN),
            small,
            1.0,
            non_finite("radial circles"),
        ),
        (radial(0.0, -1.0), small, 1.0, GeometryError::InvalidRadius),
        (
            radial(1e30, 1.0),
            small,
            1.0,
            unrepresentable("radial fragment coordinates"),
        ),
        (
            sweep(0.0, 0.0, f64::NAN),
            small,
            1.0,
            non_finite("gradient angle"),
        ),
        (
            sweep(1e300, 0.0, 1.0),
            small,
            1.0,
            unrepresentable("gradient payload"),
        ),
        (
            solid(),
            small,
            1e50,
            unrepresentable("gradient affine coefficient"),
        ),
        (
            solid(),
            far,
            1e20,
            unrepresentable("gradient rebased origin"),
        ),
    ] {
        let mut segment = Box::new(DrawSegment::new());
        let mut order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let mut state = GpuStateStack::new();
        state.concat(
            &Matrix4::scaling(scale, scale, 1.0),
            flui_layer::TransformMotion::AtRest,
        );
        let name = format!("{shader:?} over {bounds:?}");
        let paint = Paint::fill(Color::WHITE).with_shader(shader);
        assert!(
            DrawBatcher::dispatch_shader(
                &mut target,
                &state,
                bounds,
                &paint,
                ShaderGeometry::circular([0.0; 4]),
            ),
            "{name}: the caller would fill with the paint's colour"
        );
        match target.segment.recording_result() {
            Err(crate::Error::InvalidGeometry(error)) => {
                assert_eq!(error.to_string(), refusal.to_string(), "{name}");
            }
            other => panic!("{name}: {other:?}"),
        }
        assert!(target.segment.current_gradient_stops.is_empty(), "{name}");
        assert!(target.segment.runs.is_empty(), "{name}");
        assert_eq!(target.segment.charged_footprint(), (0, 0), "{name}");
        assert!(target.order.is_empty(), "{name}");
    }
}

use flui_foundation::geometry::{Offset, Rect};
use flui_painting::paint::{Paint, Shader, TileMode};
use flui_painting::styling::{Color, ColorRamp};

use super::{
    GRADIENT_STOP_TABLE_ROWS, GRADIENT_STOPS_PER_SEGMENT, MAX_GRADIENT_STOPS, ShaderGeometry,
};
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

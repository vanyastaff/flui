//! What a `KTX2` upload holds of the heap on a device without the image's block format: one
//! decoded level at a time, each dropped after its write (ADR-0474).
//!
//! A target of its own, because the counting `#[global_allocator]` is the whole binary's.
//! The device is wgpu's no-op backend, which offers no texture compression, so a `BC1`
//! image takes the decoding upload on every host.

#![cfg(feature = "testing")]

use std::sync::Arc;

use flui_engine::{
    testing::{FrameEncoder, FramePainter, record_scene_version},
    wgpu,
};
use flui_foundation::geometry::Rect;
use flui_foundation::testing::heap::{CountingAllocator, peak_live_bytes_during};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Image, Ktx2Format, Ktx2Image},
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// The side of the images' first level; each next level halves it, down to one block.
const SIDE: u32 = 1024;

/// A `BC1` block in 3-colour mode whose texels all select index 3.
const BC1_BLACK: [u8; 8] = [0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];

/// The sides of the images' levels, `SIDE` halved down to 4.
fn sides() -> impl Iterator<Item = u32> {
    std::iter::successors(Some(SIDE), |side| (*side > 4).then_some(side / 2))
}

/// A `SIDE` square image of `format` with a full chain of levels, each of `block`.
fn image(format: Ktx2Format, block: &[u8]) -> Image {
    let (block_width, block_height) = format.block_dimensions();
    let levels: Vec<Vec<u8>> = sides()
        .map(|side| block.repeat((side / block_width * (side / block_height)) as usize))
        .collect();
    let encoded = Ktx2Image::encode(format, SIDE, SIDE, &levels).expect("encodes");
    Image::from_ktx2_bytes(&encoded).expect("parses")
}

/// The most bytes live at once while a frame on a fresh no-op painter records a draw of
/// `image`, the painter's first frame having drawn and finished without it.
fn peak_of_recording(image: Image) -> u64 {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions {
                enable: true,
                ..Default::default()
            },
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        apply_limit_buckets: false,
        ..Default::default()
    }))
    .expect("the no-op backend has an adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("KTX2 upload memory test"),
        ..Default::default()
    }))
    .expect("the no-op adapter gives a device");
    assert!(
        !device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        "the upload decodes only on a device without BC"
    );
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("KTX2 upload memory target"),
        size: wgpu::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter =
        FramePainter::with_shared_device(Arc::clone(&device), Arc::clone(&queue), format, (16, 16));
    painter.set_parallel_encoding(false);

    let scene_of = |image: Option<Image>| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
            &flui_painting::paint::Paint::fill(flui_painting::styling::Color::BLACK),
        );
        if let Some(image) = image {
            canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
        }
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };
    let warm = scene_of(None);
    painter.begin_frame().expect("the warm frame begins");
    record_scene_version(&mut painter, warm.version()).expect("the warm frame records");
    let mut encoder = FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("the warm frame encodes");
    queue.submit(encoder.finish());
    painter.finish_frame();

    let drawn = scene_of(Some(image));
    painter.begin_frame().expect("the measured frame begins");
    let (peak, recorded) =
        peak_live_bytes_during(|| record_scene_version(&mut painter, drawn.version()));
    recorded.expect("the measured frame records");
    painter.finish_frame();
    peak
}

/// A `BC1` image uploaded through its decoded levels holds at most its first decoded level
/// beyond what an `RGBA8` image of the same levels holds, whose blocks are the decoded
/// bytes and upload as they are: the upload decodes a level, writes it and drops it before
/// the next. The allowance past the first level is half the second, which an upload that
/// held every decoded level at once (the later levels, a third of the first, more) exceeds
/// whatever the device keeps of the written levels.
///
/// Red-check: decode every level into a `Vec` in `TextureCache::upload_ktx2_texture` before
/// the first write, and the peak passes the allowance.
/// ```diff
/// src/resources/texture_cache.rs
///  let first = self.decode_ktx2_level(ktx2, skipped)?;
/// +        let _later: Vec<_> = (1..levels.len()).map(|mip| self.decode_ktx2_level(ktx2, skipped + mip)).collect();
/// ```
#[test]
fn a_decoding_upload_holds_one_decoded_level_at_a_time() {
    assert!(CountingAllocator::is_installed());
    let first_level = u64::from(SIDE) * u64::from(SIDE) * 4;
    let second_level = first_level / 4;

    let blocks = peak_of_recording(image(Ktx2Format::Rgba8Unorm, &[0, 0, 0, 255]));
    let decoded = peak_of_recording(image(Ktx2Format::Bc1RgbUnorm, &BC1_BLACK));

    assert!(
        decoded >= first_level,
        "the upload decoded its first level: {decoded} bytes at the peak"
    );
    assert!(
        decoded <= blocks + first_level + second_level / 2,
        "{decoded} bytes at the peak of the decoding upload, {blocks} at the peak of the \
         one that writes its blocks, and the first decoded level is {first_level}"
    );
}

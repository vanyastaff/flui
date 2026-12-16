//! External surfaces drawn from their own planes (ADR-0444): the Y'CbCr
//! conversion read back, and the access a frame holds until the GPU has run
//! it. The planes are textures these tests make once, standing in for a
//! platform import; no frame under test writes to them.
use super::*;
use crate::resources::external_textures::import::SurfacePlanes;
use flui_foundation::sync::CrossThreadMutex;
use flui_layer::{
    ExternalSurface, SurfaceAccess, SurfaceEnd, SurfaceFormat, SurfaceMemory, YuvColor, YuvMatrix,
    YuvRange,
};
use flui_painting::paint::{FilterQuality, TextureId};

const SIZE: u32 = 32;
const BT709_LIMITED: YuvColor = YuvColor::new(YuvMatrix::Bt709, YuvRange::Limited);

type Ends = Arc<CrossThreadMutex<Vec<SurfaceEnd>>>;

/// Three bytes for each quadrant of a surface: its Y, Cb and Cr codes, or
/// the red, green and blue they are drawn as.
type Quadrants = [[u8; 3]; 4];

fn plane(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
    texels: &[u8],
) -> wgpu::Texture {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("external surface test plane"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let texel_bytes = texels.len() as u32 / (width * height);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        texels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * texel_bytes),
            rows_per_image: Some(height),
        },
        size,
    );
    texture
}

/// NV12 planes of a 4x4 surface whose four 2x2 quadrants, in reading order,
/// hold the codes `quadrants`.
fn nv12_planes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    quadrants: [[u8; 3]; 4],
) -> SurfacePlanes {
    let mut luma = [0_u8; 16];
    for (index, texel) in luma.iter_mut().enumerate() {
        let quadrant = (index / 8) * 2 + (index % 4) / 2;
        *texel = quadrants[quadrant][0];
    }
    let chroma: Vec<u8> = quadrants
        .iter()
        .flat_map(|code| [code[1], code[2]])
        .collect();
    SurfacePlanes {
        first: plane(device, queue, wgpu::TextureFormat::R8Unorm, (4, 4), &luma),
        chroma: Some(plane(
            device,
            queue,
            wgpu::TextureFormat::Rg8Unorm,
            (2, 2),
            &chroma,
        )),
    }
}

fn nv12_access(color: YuvColor, ends: &Ends) -> SurfaceAccess {
    let log = Arc::clone(ends);
    SurfaceAccess::begin(
        ExternalSurface::new((4, 4), SurfaceFormat::Nv12(color), SurfaceMemory::Unbacked)
            .ended(move |end| log.lock().push(end)),
    )
}

fn assert_rgb(actual: [u8; 4], expected: [u8; 3], what: &str) {
    for channel in 0..3 {
        assert!(
            (i32::from(actual[channel]) - i32::from(expected[channel])).abs() <= 2,
            "{what}: drew {actual:?}, expected {expected:?}"
        );
    }
    assert_eq!(actual[3], 255, "{what}: video is opaque");
}

/// A frame drawn from NV12 planes shows each standard's codes as their
/// colours within two codes: the four quadrants of one surface hold four
/// colours, so a swapped plane, a flipped axis or another matrix's rows each
/// move at least one sample, and a half-opaque draw halves it.
#[test]
fn nv12_planes_are_drawn_as_the_colours_their_codes_name() {
    let (device, queue) = test_device_and_queue();
    // Black, white, red, green and blue in each standard's own codes.
    let cases: [(YuvColor, Quadrants, Quadrants); 3] = [
        (
            BT709_LIMITED,
            [
                [63, 102, 240],
                [173, 42, 26],
                [32, 240, 118],
                [235, 128, 128],
            ],
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]],
        ),
        (
            YuvColor::new(YuvMatrix::Bt601, YuvRange::Full),
            [[76, 85, 255], [150, 44, 21], [29, 255, 107], [0, 128, 128]],
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 0, 0]],
        ),
        (
            YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited),
            [[74, 97, 240], [164, 47, 25], [29, 240, 119], [16, 128, 128]],
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 0, 0]],
        ),
    ];
    let id = TextureId::new(40);
    for (color, codes, colours) in cases {
        let planes = nv12_planes(&device, &queue, codes);
        let access = nv12_access(color, &Ends::default());
        let pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            painter
                .external_texture_registry_mut()
                .install(id, planes, &access)
                .expect("planes that fit their surface");
            painter.draw_texture(
                id,
                Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                None,
                FilterQuality::None,
                1.0,
            );
        });
        for (quadrant, expected) in colours.into_iter().enumerate() {
            let (x, y) = (
                8 + 16 * (quadrant as u32 % 2),
                8 + 16 * (quadrant as u32 / 2),
            );
            assert_rgb(
                pixel_at(&pixels, SIZE, x, y),
                expected,
                &format!("{color:?} quadrant {quadrant}"),
            );
        }
    }

    let white = [[235, 128, 128]; 4];
    let planes = nv12_planes(&device, &queue, white);
    let access = nv12_access(BT709_LIMITED, &Ends::default());
    let pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        painter
            .external_texture_registry_mut()
            .install(id, planes, &access)
            .expect("planes that fit their surface");
        painter.draw_texture(
            id,
            Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
            None,
            FilterQuality::Low,
            0.5,
        );
    });
    assert_rgb(
        pixel_at(&pixels, SIZE, 16, 16),
        [128, 128, 128],
        "white at half opacity over black",
    );
}

/// P010 planes (`R16Unorm` luma, `Rg16Unorm` chroma with 10-bit codes in the
/// upper 10 bits) of a 4x4 surface whose four 2x2 quadrants hold `quadrants`.
fn p010_planes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    quadrants: [[u16; 3]; 4],
) -> SurfacePlanes {
    let mut luma = [0_u16; 16];
    for (index, texel) in luma.iter_mut().enumerate() {
        let quadrant = (index / 8) * 2 + (index % 4) / 2;
        *texel = quadrants[quadrant][0] << 6;
    }
    let chroma: Vec<u16> = quadrants
        .iter()
        .flat_map(|code| [code[1] << 6, code[2] << 6])
        .collect();
    SurfacePlanes {
        first: plane(
            device,
            queue,
            wgpu::TextureFormat::R16Unorm,
            (4, 4),
            bytemuck::cast_slice(&luma),
        ),
        chroma: Some(plane(
            device,
            queue,
            wgpu::TextureFormat::Rg16Unorm,
            (2, 2),
            bytemuck::cast_slice(&chroma),
        )),
    }
}

fn p010_access(color: YuvColor, ends: &Ends) -> SurfaceAccess {
    let log = Arc::clone(ends);
    SurfaceAccess::begin(
        ExternalSurface::new((4, 4), SurfaceFormat::P010(color), SurfaceMemory::Unbacked)
            .ended(move |end| log.lock().push(end)),
    )
}

/// A frame drawn from 10-bit P010 planes shows each standard's 10-bit codes
/// as their colours within two 8-bit codes.
#[test]
fn p010_planes_are_drawn_as_the_colours_their_codes_name() {
    let (device, queue) = test_device_and_queue();
    if !device
        .features()
        .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
    {
        return;
    }
    // 10-bit Y, Cb, Cr codes for red, green, blue, and white/black in each standard.
    let cases: [(YuvColor, [[u16; 3]; 4], Quadrants); 3] = [
        (
            BT709_LIMITED,
            [
                [250, 409, 960],
                [690, 167, 102],
                [127, 960, 471],
                [940, 512, 512],
            ],
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]],
        ),
        (
            YuvColor::new(YuvMatrix::Bt601, YuvRange::Full),
            [
                [306, 339, 1023],
                [601, 174, 83],
                [117, 1023, 429],
                [0, 512, 512],
            ],
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 0, 0]],
        ),
        (
            YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited),
            [
                [294, 387, 960],
                [658, 189, 100],
                [116, 960, 477],
                [64, 512, 512],
            ],
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 0, 0]],
        ),
    ];
    let id = TextureId::new(45);
    for (color, codes, colours) in cases {
        let planes = p010_planes(&device, &queue, codes);
        let access = p010_access(color, &Ends::default());
        let pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            painter
                .external_texture_registry_mut()
                .install(id, planes, &access)
                .expect("P010 planes that fit their surface");
            painter.draw_texture(
                id,
                Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                None,
                FilterQuality::None,
                1.0,
            );
        });
        for (quadrant, expected) in colours.into_iter().enumerate() {
            let (x, y) = (
                8 + 16 * (quadrant as u32 % 2),
                8 + 16 * (quadrant as u32 / 2),
            );
            assert_rgb(
                pixel_at(&pixels, SIZE, x, y),
                expected,
                &format!("P010 {color:?} quadrant {quadrant}"),
            );
        }
    }
}

/// Planes that do not fit their surface's format are refused, and the
/// texture keeps the allocation it had.
#[test]
fn planes_that_do_not_fit_their_surface_are_refused() {
    use crate::{Error, ExternalTextureError};
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    );
    let id = TextureId::new(41);
    let access = nv12_access(BT709_LIMITED, &Ends::default());
    let registry = painter.external_texture_registry_mut();
    registry
        .install(
            id,
            nv12_planes(&device, &queue, [[16, 128, 128]; 4]),
            &access,
        )
        .expect("planes that fit");

    let luma = || {
        plane(
            &device,
            &queue,
            wgpu::TextureFormat::R8Unorm,
            (4, 4),
            &[0; 16],
        )
    };
    let refused = [
        // No chroma plane.
        SurfacePlanes {
            first: luma(),
            chroma: None,
        },
        // A chroma plane at the luma plane's size.
        SurfacePlanes {
            first: luma(),
            chroma: Some(plane(
                &device,
                &queue,
                wgpu::TextureFormat::Rg8Unorm,
                (4, 4),
                &[0; 32],
            )),
        },
        // A chroma plane of one channel.
        SurfacePlanes {
            first: luma(),
            chroma: Some(plane(
                &device,
                &queue,
                wgpu::TextureFormat::R8Unorm,
                (2, 2),
                &[0; 4],
            )),
        },
    ];
    for planes in refused {
        assert!(matches!(
            registry.install(id, planes, &access),
            Err(Error::ExternalTexture(
                ExternalTextureError::InvalidChromaPlane { .. }
            ))
        ));
    }
    // An RGB plane where the format's luma plane goes.
    let rgba = SurfacePlanes {
        first: plane(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            (4, 4),
            &[0; 64],
        ),
        chroma: None,
    };
    assert!(matches!(
        registry.install(id, rgba, &access),
        Err(Error::ExternalTexture(
            ExternalTextureError::UnsupportedFormat { .. }
        ))
    ));
    // Luma of another size than the surface states.
    let small = SurfacePlanes {
        first: plane(
            &device,
            &queue,
            wgpu::TextureFormat::R8Unorm,
            (2, 2),
            &[0; 4],
        ),
        chroma: Some(plane(
            &device,
            &queue,
            wgpu::TextureFormat::Rg8Unorm,
            (1, 1),
            &[0; 2],
        )),
    };
    assert!(matches!(
        registry.install(id, small, &access),
        Err(Error::ExternalTexture(
            ExternalTextureError::InvalidSize { .. }
        ))
    ));
    assert_eq!(
        registry
            .get(id)
            .map(crate::resources::external_textures::ExternalTextureEntry::size),
        Some((4, 4)),
        "the texture keeps the allocation it had"
    );
}

/// A surface a submitted frame sampled stays the raster side's until the GPU
/// has run that frame, though the texture has moved on to the next surface
/// and the frame's CPU side is finished; then its producer is told once.
#[test]
fn a_sampled_surface_ends_only_after_the_gpu_has_run_its_frame() {
    let (device, queue) = test_device_and_queue();
    let (_target, view) = crate::tests::support::create_target(
        &device,
        "external surface lifetime",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    );
    let id = TextureId::new(42);
    let (first, second) = (Ends::default(), Ends::default());
    let install = |painter: &mut FramePainter, ends: &Ends| {
        let access = nv12_access(BT709_LIMITED, ends);
        painter
            .external_texture_registry_mut()
            .install(
                id,
                nv12_planes(&device, &queue, [[16, 128, 128]; 4]),
                &access,
            )
            .expect("planes that fit");
        access.mark_sampled();
    };

    painter.begin_frame().expect("frame");
    install(&mut painter, &first);
    painter.draw_texture(
        id,
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
        FilterQuality::Low,
        1.0,
    );
    let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("encoded draw");
    let index = painter.submit_encoder(encoder).expect("submission");
    // The decoder's next surface takes the texture over.
    install(&mut painter, &second);
    painter.finish_frame();
    assert!(
        first.lock().is_empty(),
        "the submitted frame still samples the first surface"
    );

    device
        .poll(wgpu::PollType::Wait {
            submission_index: index,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .expect("bounded completion");
    assert_eq!(*first.lock(), [SurfaceEnd::Sampled]);
    assert!(second.lock().is_empty(), "the texture holds the second");

    painter.external_texture_registry_mut().unregister(id);
    assert_eq!(*second.lock(), [SurfaceEnd::Sampled]);
}

/// A frame that recorded a surface and then failed lets it go when the frame
/// is finished: nothing was submitted, so nothing waits for the GPU.
#[test]
fn a_failed_frame_lets_its_surface_go() {
    let (device, queue) = test_device_and_queue();
    let (_target, view) = crate::tests::support::create_target(
        &device,
        "external surface failed frame",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    );
    let id = TextureId::new(43);
    let ends = Ends::default();
    painter.begin_frame().expect("frame");
    {
        let access = nv12_access(BT709_LIMITED, &ends);
        painter
            .external_texture_registry_mut()
            .install(
                id,
                nv12_planes(&device, &queue, [[16, 128, 128]; 4]),
                &access,
            )
            .expect("planes that fit");
        access.mark_sampled();
    }
    let whole = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
    painter.draw_texture(id, whole, None, FilterQuality::Low, 1.0);
    // An unregistered texture fails the frame after the surface was recorded.
    painter.draw_texture(TextureId::new(99), whole, None, FilterQuality::Low, 1.0);
    painter.external_texture_registry_mut().unregister(id);
    assert!(
        ends.lock().is_empty(),
        "the recorded draw holds the surface"
    );

    let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
    assert!(painter.render_to_view(&view, &mut encoder).is_err());
    drop(encoder);
    painter.finish_frame();
    assert_eq!(*ends.lock(), [SurfaceEnd::Sampled]);
}

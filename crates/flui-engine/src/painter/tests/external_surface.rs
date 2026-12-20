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

/// Encodes nonlinear source R'G'B' in `[0.0, 1.0]` into 10-bit P010 `[Y, Cb, Cr]`
/// codes (`0..=1023`, before the `<< 6` shift `p010_planes` applies).
fn encode_p010_code10(color: YuvColor, [r, g, b]: [f32; 3]) -> [u16; 3] {
    let (kr, kb) = match color.matrix {
        YuvMatrix::Bt601 => (0.299_f64, 0.114_f64),
        YuvMatrix::Bt709 => (0.2126_f64, 0.0722_f64),
        YuvMatrix::Bt2020 => (0.2627_f64, 0.0593_f64),
        _ => unreachable!("known test matrix"),
    };
    let kg = 1.0 - kr - kb;
    let [r, g, b] = [f64::from(r), f64::from(g), f64::from(b)];
    let y = kr * r + kg * g + kb * b;
    let cb = (b - y) / (2.0 * (1.0 - kb));
    let cr = (r - y) / (2.0 * (1.0 - kr));
    let (y10, cb10, cr10) = match color.range {
        YuvRange::Limited => (64.0 + 876.0 * y, 512.0 + 896.0 * cb, 512.0 + 896.0 * cr),
        YuvRange::Full => (1023.0 * y, 512.0 + 1023.0 * cb, 512.0 + 1023.0 * cr),
    };
    [
        y10.round().clamp(0.0, 1023.0) as u16,
        cb10.round().clamp(0.0, 1023.0) as u16,
        cr10.round().clamp(0.0, 1023.0) as u16,
    ]
}

fn render_to_rgba16f_at_headroom(
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    size: u32,
    headroom: f32,
    draw: impl FnOnce(&mut FramePainter),
) -> Vec<[f32; 4]> {
    let format = wgpu::TextureFormat::Rgba16Float;
    let (target, view) = crate::tests::support::create_target(
        device,
        "external YUV Rgba16Float readback",
        size,
        size,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        format,
        (size, size),
    );
    painter.begin_frame().expect("frame begins");
    painter.sample_images_for(headroom);
    draw(&mut painter);
    let mut encoder = crate::frame::encoder::FrameEncoder::new(device, None);
    painter
        .render_to_view_with_load(&view, wgpu::LoadOp::Clear(wgpu::Color::BLACK), &mut encoder)
        .expect("render external YUV to Rgba16Float");
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();

    let raw = crate::tests::support::readback_texels(device, queue, &target, size, size, 8);
    raw.as_chunks::<8>()
        .0
        .iter()
        .map(|px| {
            std::array::from_fn(|ch| {
                crate::headless::f16_to_f32(u16::from_le_bytes([px[ch * 2], px[ch * 2 + 1]]))
            })
        })
        .collect()
}

/// 10-bit `P010` `BT.2020 + PQ` and `BT.2020 + HLG` frames convert their
/// Y'CbCr matrix, transfer function (SMPTE ST 2084 PQ and ARIB STD-B67 HLG
/// inverse OETF + 1000-nit OOTF over 203-nit white) and BT.2020 primaries into
/// the extended-range sRGB working space: scene-referred above `1.0` and
/// wide-gamut below `0.0` on an HDR window (`headroom = 4.0`), and
/// hue-preserving peak-scaled to `<= 1.0` on an SDR window (`headroom = 1.0`).
#[test]
fn p010_bt2020_pq_and_hlg_planes_render_to_hdr_and_sdr_targets() {
    use flui_layer::{YuvPrimaries, YuvTransfer};
    use flui_painting::styling::srgb_to_linear;

    fn pq_oetf(nits: f32) -> f32 {
        const M1: f32 = 2610.0 / 16384.0;
        const M2: f32 = 2523.0 / 4096.0 * 128.0;
        const C1: f32 = 3424.0 / 4096.0;
        const C2: f32 = 2413.0 / 4096.0 * 32.0;
        const C3: f32 = 2392.0 / 4096.0 * 32.0;
        if nits <= 0.0 {
            return 0.0;
        }
        let p = (nits / 10_000.0).powf(M1);
        ((C1 + C2 * p) / (1.0 + C3 * p)).powf(M2)
    }

    fn hue([r, g, b]: [f32; 3]) -> f32 {
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let deg = if max == r {
            60.0 * ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        };
        deg.rem_euclid(360.0)
    }

    let (device, queue) = test_device_and_queue();
    if !device
        .features()
        .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
    {
        return;
    }
    let id = TextureId::new(46);
    let quadrant_px = |pixels: &[[f32; 4]], q: usize| -> [f32; 4] {
        let x = 8 + 16 * (q as u32 % 2);
        let y = 8 + 16 * (q as u32 / 2);
        pixels[(y * SIZE + x) as usize]
    };

    // 1. P010 BT.2020 + PQ:
    //    Q0: 203-nit reference white -> linear [1, 1, 1]
    //    Q1: 812-nit highlight white (4x SDR white) -> linear [4, 4, 4] at h = 4, [1, 1, 1] at h = 1
    //    Q2: warm HDR highlight [812, 406, 101.5] nits -> hue-preserved at h = 1 vs scene-referred at h = 4
    //    Q3: pure BT.2020 primary red at 203 nits -> wide-gamut extended sRGB (R > 1, G < 0, B < 0)
    let pq_color = YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited)
        .with_primaries(YuvPrimaries::Bt2020)
        .with_transfer(YuvTransfer::Pq);
    let pq_nonlinear = [
        [pq_oetf(203.0); 3],
        [pq_oetf(812.0); 3],
        [pq_oetf(812.0), pq_oetf(406.0), pq_oetf(101.5)],
        [pq_oetf(203.0), 0.0, 0.0],
    ];
    let pq_codes = pq_nonlinear.map(|rgb| encode_p010_code10(pq_color, rgb));

    for headroom in [4.0_f32, 1.0_f32] {
        let planes = p010_planes(&device, &queue, pq_codes);
        let access = p010_access(pq_color, &Ends::default());
        let drawn = render_to_rgba16f_at_headroom(&device, &queue, SIZE, headroom, |painter| {
            painter
                .external_texture_registry_mut()
                .install(id, planes, &access)
                .expect("P010 PQ planes");
            painter.draw_texture(
                id,
                Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                None,
                FilterQuality::None,
                1.0,
            );
        });

        for (q, nonlinear) in pq_nonlinear.into_iter().enumerate() {
            let actual = quadrant_px(&drawn, q);
            assert!((actual[3] - 1.0).abs() < 1e-3, "opaque video alpha");
            let actual_lin = [actual[0], actual[1], actual[2]].map(srgb_to_linear);
            let want_lin = pq_color
                .to_working_srgb(nonlinear, headroom)
                .map(srgb_to_linear);
            for ch in 0..3 {
                assert!(
                    (actual_lin[ch] - want_lin[ch]).abs() <= 0.03 * want_lin[ch].abs() + 2e-2,
                    "P010 PQ h = {headroom} Q{q} ch {ch}: got {actual_lin:?}, expected {want_lin:?}"
                );
            }
        }
        if headroom > 1.0 {
            let q1_lin = [0, 1, 2].map(|c| srgb_to_linear(quadrant_px(&drawn, 1)[c]));
            assert!(
                (q1_lin[0] - 4.0).abs() < 0.1,
                "812-nit PQ white is 4.0x SDR white on HDR target: {q1_lin:?}"
            );
            let q3_srgb = quadrant_px(&drawn, 3);
            assert!(
                q3_srgb[0] > 1.15 && q3_srgb[1] < -0.25 && q3_srgb[2] < -0.05,
                "BT.2020 red keeps wide-gamut extended sRGB channels: {q3_srgb:?}"
            );
        } else {
            let hdr_warm = pq_color
                .to_working_srgb(pq_nonlinear[2], 4.0)
                .map(srgb_to_linear);
            let sdr_warm = [0, 1, 2].map(|c| srgb_to_linear(quadrant_px(&drawn, 2)[c]));
            assert!(
                sdr_warm.iter().all(|&c| c <= 1.0 + 5e-3) && (sdr_warm[0] - 1.0).abs() < 2e-2,
                "SDR headroom = 1 scales PQ highlight peak to 1.0: {sdr_warm:?}"
            );
            assert!(
                (hue(sdr_warm) - hue(hdr_warm)).abs() < 2.0,
                "SDR headroom = 1 preserves PQ highlight hue: {} vs {}",
                hue(sdr_warm),
                hue(hdr_warm)
            );
        }
    }

    // 2. P010 BT.2020 + HLG:
    //    Q0: 75% HLG reference white -> linear [1, 1, 1] (203 nits)
    //    Q1: 100% HLG nominal peak -> linear [1000/203; 3] (~4.926) at h = 4, [1, 1, 1] at h = 1
    //    Q2: coloured HLG highlight [1.0, 0.75, 0.45] -> luminance-weighted OOTF
    //    Q3: black [0, 0, 0] -> [0, 0, 0]
    let hlg_color = YuvColor::new(YuvMatrix::Bt2020, YuvRange::Limited)
        .with_primaries(YuvPrimaries::Bt2020)
        .with_transfer(YuvTransfer::Hlg);
    let hlg_nonlinear = [
        [0.75_f32, 0.75, 0.75],
        [1.0, 1.0, 1.0],
        [1.0, 0.75, 0.45],
        [0.0, 0.0, 0.0],
    ];
    let hlg_codes = hlg_nonlinear.map(|rgb| encode_p010_code10(hlg_color, rgb));

    for headroom in [4.0_f32, 1.0_f32] {
        let planes = p010_planes(&device, &queue, hlg_codes);
        let access = p010_access(hlg_color, &Ends::default());
        let drawn = render_to_rgba16f_at_headroom(&device, &queue, SIZE, headroom, |painter| {
            painter
                .external_texture_registry_mut()
                .install(id, planes, &access)
                .expect("P010 HLG planes");
            painter.draw_texture(
                id,
                Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                None,
                FilterQuality::None,
                1.0,
            );
        });

        for (q, nonlinear) in hlg_nonlinear.into_iter().enumerate() {
            let actual = quadrant_px(&drawn, q);
            let actual_lin = [actual[0], actual[1], actual[2]].map(srgb_to_linear);
            let want_lin = hlg_color
                .to_working_srgb(nonlinear, headroom)
                .map(srgb_to_linear);
            for ch in 0..3 {
                assert!(
                    (actual_lin[ch] - want_lin[ch]).abs() <= 0.03 * want_lin[ch].abs() + 2e-2,
                    "P010 HLG h = {headroom} Q{q} ch {ch}: got {actual_lin:?}, expected {want_lin:?}"
                );
            }
        }
        if headroom > 1.0 {
            let q0_lin = [0, 1, 2].map(|c| srgb_to_linear(quadrant_px(&drawn, 0)[c]));
            let q1_lin = [0, 1, 2].map(|c| srgb_to_linear(quadrant_px(&drawn, 1)[c]));
            assert!(
                (q0_lin[0] - 1.0).abs() < 0.03 && (q1_lin[0] - 1000.0 / 203.0).abs() < 0.1,
                "HLG 75% is 1.0 and 100% is 1000/203 on HDR target: Q0={q0_lin:?}, Q1={q1_lin:?}"
            );
        } else {
            let hdr_col = hlg_color
                .to_working_srgb(hlg_nonlinear[2], 4.0)
                .map(srgb_to_linear);
            let sdr_col = [0, 1, 2].map(|c| srgb_to_linear(quadrant_px(&drawn, 2)[c]));
            assert!(
                sdr_col.iter().all(|&c| c <= 1.0 + 5e-3)
                    && (hue(sdr_col) - hue(hdr_col)).abs() < 2.0,
                "SDR headroom = 1 scales HLG highlight and preserves hue: {sdr_col:?}"
            );
        }
    }
}

//! Which fonts a window's painter draws with after it was rebuilt or lent, and glyphs whose
//! bearings lie at the ends of the integers.

use std::sync::Arc;

use super::{FramePainter, READBACK_FORMAT, render_to_rgba, test_device_and_queue};

pub(super) fn plugin_fonts_survive_format_replacement() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Plugin,
        FontsDisplaced::FormatChanged,
    );
}

pub(super) fn plugin_fonts_survive_domain_replacement() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Plugin,
        FontsDisplaced::DomainReplaced,
    );
}

pub(super) fn ordinary_fonts_retain_sources_after_replacement() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Ordinary,
        FontsDisplaced::DomainReplaced,
    );
}

pub(super) fn plugin_fonts_survive_another_windows_ordinary_frame() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Plugin,
        FontsDisplaced::OtherWindow,
    );
}

pub(super) fn ordinary_fonts_survive_another_windows_plugin_frame() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Ordinary,
        FontsDisplaced::OtherWindow,
    );
}

pub(super) fn horizontal_glyph_bearings_do_not_overflow_before_clipping() {
    extreme_glyph_bearings_do_not_overflow_before_clipping(flui_foundation::geometry::Point::new(
        f64::from(i32::MIN),
        0.0,
    ));
}

pub(super) fn vertical_glyph_bearings_do_not_overflow_before_clipping() {
    extreme_glyph_bearings_do_not_overflow_before_clipping(flui_foundation::geometry::Point::new(
        0.0,
        f64::from(i32::MIN),
    ));
}

fn extreme_glyph_bearings_do_not_overflow_before_clipping(
    origin: flui_foundation::geometry::Point<f64>,
) {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::{Offset, Point};
    use flui_painting::glyphs::FontRasterizer;
    use flui_painting::styling::Color;
    use flui_painting::typography::{TextSpan, TextStyle};
    use flui_painting::{
        Canvas, DrawOp, FontCollection, TextContext, TextPainter, glyphs::GlyphRasterizer,
    };

    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(TextSpan::styled(
            "j",
            TextStyle::new().with_font_size(24.0).with_height(0.0),
        ))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, f64::INFINITY)
        .expect("glyph bearing fixture has valid text geometry");
    let mut canvas = Canvas::new();
    text.paint(&mut canvas, Offset::ZERO);
    let list = canvas.finish();
    let paragraph = list
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("public paint records the paragraph");
    let run = paragraph.runs().next().expect("bundled glyph run");
    let mut rasterizer = FontRasterizer::new();
    let key = rasterizer
        .fonts_mut()
        .prepare_run(&run)
        .expect("face registers");
    let (device, queue) = test_device_and_queue();
    let reference = render_to_rgba(&device, &queue, 64, wgpu::Color::WHITE, |painter| {
        painter.draw_paragraph(&paragraph, Point::new(8.0, 24.0), Color::BLACK);
    });
    assert!(
        reference.as_chunks::<4>().0.iter().any(|p| p[0] < 200),
        "visible reference has real glyph ink"
    );
    {
        let glyph = run
            .placed_glyphs(key, (0.0, 0.0), (origin.x, origin.y), 1.0)
            .next()
            .expect("extreme placed origin is admitted");
        let bitmap = rasterizer
            .rasterize(glyph.key)
            .expect("fixture glyph rasterizes");
        assert!(
            i64::from(glyph.x) + i64::from(bitmap.left()) < i64::from(i32::MIN)
                || i64::from(glyph.y) - i64::from(bitmap.top()) < i64::from(i32::MIN),
            "fixture bearing crosses the integer endpoint"
        );
        let actual = render_to_rgba(&device, &queue, 64, wgpu::Color::WHITE, |painter| {
            painter.draw_paragraph(&paragraph, origin, Color::BLACK);
            painter.draw_paragraph(&paragraph, Point::new(8.0, 24.0), Color::BLACK);
        });
        assert_eq!(
            actual, reference,
            "clipped endpoint must preserve the next visible glyph"
        );
    }
}

/// What leaves a window's painter on a font namespace other than the one the
/// window's last frame drew with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FontsDisplaced {
    FormatChanged,
    DomainReplaced,
    OtherWindow,
}

/// A window whose painter was rebuilt for a new device domain or working
/// format draws its next frame with its own namespace's policy, though the
/// frame asks for no reset. One whose painter another window's frame switched
/// finds its own faces, and a reset drops them: its real atlas, including
/// opaque source retirement.
fn window_keeps_its_font_policy(
    source: crate::frame::protocol::FontSource,
    displaced: FontsDisplaced,
) {
    use flui_painting::glyphs::GlyphRasterizer;
    use flui_painting::glyphs::{FaceKey, FontRasterizer, GlyphKey, SubpixelBin};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Source {
        bytes: Vec<u8>,
        reads: Arc<AtomicUsize>,
        drops: Arc<AtomicUsize>,
    }
    impl AsRef<[u8]> for Source {
        fn as_ref(&self) -> &[u8] {
            self.reads.fetch_add(1, Ordering::Relaxed);
            &self.bytes
        }
    }
    impl Drop for Source {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (device, queue) = test_device_and_queue();
    let domain = crate::device::domain::DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let mut frame = crate::frame::protocol::FrameProtocol::new();
    let mut painter = FramePainter::with_domain(Arc::clone(&domain), READBACK_FORMAT, (32, 32));
    frame.select_font_source(&mut painter, source, false);
    let face = FaceKey {
        blob_id: 1,
        index: 0,
    };
    painter
        .glyph_atlas
        .rasterizer_mut()
        .fonts_mut()
        .register_face(face, Arc::new(flui_painting::fonts::MATERIAL_ICONS_REGULAR))
        .expect("old namespace face registers");

    match displaced {
        // A new domain on recovery, or a changed format on the existing
        // domain: `GpuContext` builds the replacement painter, which starts
        // on the ordinary namespace whatever the window's last frame drew.
        FontsDisplaced::DomainReplaced | FontsDisplaced::FormatChanged => {
            let (replacement_domain, format) = if displaced == FontsDisplaced::DomainReplaced {
                (
                    crate::device::domain::DeviceDomain::new(device, queue),
                    READBACK_FORMAT,
                )
            } else {
                (domain, wgpu::TextureFormat::Bgra8Unorm)
            };
            painter = FramePainter::with_domain(replacement_domain, format, (32, 32));
        }
        // Another window of the context draws a scene of the other namespace
        // through the same painter.
        FontsDisplaced::OtherWindow => {
            let other = match source {
                crate::frame::protocol::FontSource::Ordinary => {
                    crate::frame::protocol::FontSource::Plugin
                }
                crate::frame::protocol::FontSource::Plugin => {
                    crate::frame::protocol::FontSource::Ordinary
                }
            };
            crate::frame::protocol::FrameProtocol::new().select_font_source(
                &mut painter,
                other,
                false,
            );
            painter
                .glyph_atlas
                .rasterizer_mut()
                .fonts_mut()
                .register_face(face, Arc::new(flui_painting::fonts::ROBOTO_REGULAR))
                .expect("a face key names another face in another namespace");
        }
    }
    // The window's next frame names its namespace with no reset, as a warm
    // plugin frame does: the painter it finds must serve that namespace.
    frame.select_font_source(&mut painter, source, false);
    if displaced == FontsDisplaced::OtherWindow {
        let kept = painter
            .glyph_atlas
            .rasterizer_mut()
            .fonts_mut()
            .register_face(face, Arc::new(flui_painting::fonts::ROBOTO_REGULAR));
        assert!(kept.is_err(), "the window's faces waited for it");
        // Its scene is loaded anew, with the blob ids of the last one.
        frame.select_font_source(&mut painter, source, true);
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let backing = Arc::new(Source {
        bytes: flui_painting::fonts::ROBOTO_REGULAR.to_vec(),
        reads: Arc::clone(&reads),
        drops: Arc::clone(&drops),
    });
    painter
        .glyph_atlas
        .rasterizer_mut()
        .fonts_mut()
        .register_face(face, backing.clone())
        .expect("replacement namespace admits different bytes under the same face key");
    drop(backing);
    reads.store(0, Ordering::Relaxed);
    let key = GlyphKey::new(face, 36, 18.0, SubpixelBin::Zero);
    let mut reference = FontRasterizer::new();
    reference
        .fonts_mut()
        .register_face(face, Arc::new(flui_painting::fonts::ROBOTO_REGULAR))
        .expect("reference face registers");
    let expected = reference
        .rasterize(key)
        .expect("reference glyph rasterizes");
    assert!(
        expected.width() > 0 && expected.height() > 0,
        "sample glyph has ink"
    );
    let actual = painter
        .glyph_atlas
        .rasterizer_mut()
        .rasterize(key)
        .expect("replacement glyph rasterizes after caller source retirement");
    assert_eq!(actual, expected, "replacement draws the new font");
    let slot = painter
        .glyph_atlas
        .slot(key)
        .expect("replacement atlas uploads the glyph");
    assert_eq!(slot.size, [expected.width(), expected.height()]);
    match source {
        crate::frame::protocol::FontSource::Plugin => {
            assert_eq!(
                drops.load(Ordering::Relaxed),
                1,
                "plugin source retires before painter"
            );
            assert_eq!(
                reads.load(Ordering::Relaxed),
                0,
                "glyph reads use host-owned bytes"
            );
        }
        crate::frame::protocol::FontSource::Ordinary => {
            assert_eq!(
                drops.load(Ordering::Relaxed),
                0,
                "ordinary source retains weak-cache identity"
            );
            assert!(
                reads.load(Ordering::Relaxed) > 0,
                "ordinary glyph reads retained shared source"
            );
        }
    }
    drop(painter);
    assert_eq!(
        drops.load(Ordering::Relaxed),
        1,
        "source is retired exactly once"
    );
}

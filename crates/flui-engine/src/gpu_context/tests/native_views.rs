//! The native views of a window's frames: the surface that shows what lies under it while the
//! window holds one, and what the window is told of where they stand (ADR-0577 §3, §4).

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Matrix4, Rect, Size, snap};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{IdMint, NativeViewId};
use flui_layer::{
    CubicBezier, CubicBezierTrack, DamageRegion, FullReason, MotionTrack, Scene, SceneBuilder,
    TrackTime, TransformLayer, TransformTrack,
};
use flui_painting::Canvas;
use flui_platform::native_view::NativeViewTransforms::{Affine, Upright};
use flui_platform::native_view::{NativeViewLayer, NativeViewPlacement};
use flui_platform::{ColorGamut, DisplayColor};
use wgpu::CompositeAlphaMode::{Opaque, PreMultiplied};

use super::{drawn_frame, noop_context_with_a_window};
use crate::SurfaceColor;
use crate::executor::{FontReset, PresentOutcome, RasterBackend, SlotId};
use crate::surface::configuration::SurfaceOffer;
use crate::testing::ToldOfNativeViews::{OfFrame, Settled};
use crate::testing::{AcquireScript, FakeWindow, ScriptedAcquire, ToldOfNativeViews};
use crate::tests::native_view_readback::{BetweenPixels, scenes_between_pixels};

/// The view's box in its own drawing, in logical pixels.
const DST: Rect<f64> = Rect::from_ltrb(1.0, 2.0, 5.0, 6.0);

fn view_id() -> NativeViewId {
    IdMint::new().next().expect("a fresh mint issues")
}

/// A scene that draws `view` over [`DST`] under `transform`.
fn scene_of(view: NativeViewId, transform: TransformLayer) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_native_view(view, DST);
    let mut builder = SceneBuilder::new();
    builder.push_transform(transform);
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A display at twice the logical size, scrolled by 3 and 1 device pixels.
fn scrolled() -> Matrix4 {
    Matrix4::translation(3.0, -1.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0)
}

/// Where a view of [`DST`] under [`scrolled`] stands: from its own corner, with the display's
/// scale in it, and cut by the surface's edges.
fn placed_where_scrolled(view: NativeViewId) -> NativeViewPlacement {
    NativeViewPlacement::new(
        view,
        Size::new(4.0, 4.0),
        Matrix4::translation(5.0, 3.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0),
        Rect::from_ltrb(5.0, 3.0, 13.0, 11.0),
    )
}

/// A window of 32 by 16 pixels whose surface offers `alpha_modes`, a 10-bit format of a wide
/// display and 8 bits, asked for a wide gamut.
struct Window {
    context: super::GpuContext,
    slot: SlotId,
    host: Arc<FakeWindow>,
}

impl Window {
    fn new(alpha_modes: Vec<wgpu::CompositeAlphaMode>, acquires: impl Into<AcquireScript>) -> Self {
        let offered = |format, color_spaces| wgpu::SurfaceFormatCapabilities {
            format,
            color_spaces,
        };
        let wide = wgpu::SurfaceColorSpaces::SRGB.union(wgpu::SurfaceColorSpaces::DISPLAY_P3);
        let format_capabilities = vec![
            offered(wgpu::TextureFormat::Rgb10a2Unorm, wide),
            offered(wgpu::TextureFormat::Bgra8Unorm, wide),
        ];
        let offer = Arc::new(SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: format_capabilities.iter().map(|it| it.format).collect(),
                format_capabilities,
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes,
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        let (mut context, slot, host, _refused) = noop_context_with_a_window(|surface| {
            let mut window = crate::surface::slot::WindowSlot::configured_without_capabilities(
                surface,
                (32, 16),
                acquires,
            );
            window.doubles.offered = Some(offer);
            window.set_surface_color(SurfaceColor::WideGamut);
            window
        });
        let (window, gpu) = context.window_slot(slot).expect("the window slot");
        window
            .set_display_color(&gpu, DisplayColor::Standard(ColorGamut::DisplayP3))
            .expect("the surface configures for its display");
        Self {
            context,
            slot,
            host,
        }
    }

    fn frame_at(&mut self, scene: &Scene, at: TrackTime) -> crate::error::Result<PresentOutcome> {
        let whole = DamageRegion::Full(FullReason::FirstFrame);
        self.context
            .render(self.slot, drawn_frame(), scene, whole, at)
    }

    fn frame(&mut self, scene: &Scene) -> crate::error::Result<PresentOutcome> {
        self.frame_at(scene, TrackTime::REST)
    }

    /// The alpha mode and the format its surface is configured with.
    fn configured(&mut self) -> (wgpu::CompositeAlphaMode, wgpu::TextureFormat) {
        let (window, _) = self
            .context
            .window_slot(self.slot)
            .expect("the window slot");
        let formats = window.formats().expect("a configured surface");
        let alpha = window
            .configured_alpha_mode()
            .expect("a configured surface");
        (alpha, formats.presented)
    }

    /// The views the window was told of last.
    fn placed(&self) -> Vec<NativeViewPlacement> {
        let told = self.host.take_told_of_native_views();
        match told.as_slice() {
            [OfFrame { placed, .. }, Settled { .. }] => placed.clone(),
            other => panic!("one frame told of, not {other:?}"),
        }
    }
}

/// A window's surface is opaque, in the deepest format its display takes, until it holds a native
/// view. Then it shows what lies under it, in a format whose alpha has more than four steps, and
/// goes back with the last view. A window of no views is told nothing of them.
///
/// Red-check: leave out `without_two_bit_alpha`, and the surface with a view has two bits of alpha.
///
/// ```diff
/// --- a/crates/flui-engine/src/surface/slot.rs
/// +++ b/crates/flui-engine/src/surface/slot.rs
/// @@
/// -            Arc::new(offer.without_two_bit_alpha())
/// +            offer
/// ```
#[test]
fn a_surface_shows_what_is_under_it_while_the_window_holds_a_native_view() {
    let mut window = Window::new(vec![Opaque, PreMultiplied], ScriptedAcquire::Success);
    let scene = scene_of(view_id(), TransformLayer::at_rest(scrolled()));
    let deep = (Opaque, wgpu::TextureFormat::Rgb10a2Unorm);
    assert_eq!(window.configured(), deep, "before any frame");
    window.frame(&scene).expect("a frame");
    assert_eq!(window.configured(), deep, "no view is held");
    assert_eq!(window.host.take_told_of_native_views(), []);

    window
        .host
        .hold_native_views(Some(NativeViewLayer::new(Upright)));
    window.frame(&scene).expect("a frame");
    let with_a_view = (PreMultiplied, wgpu::TextureFormat::Bgra8Unorm);
    assert_eq!(window.configured(), with_a_view);
    assert_eq!(window.placed().len(), 1);

    window.host.hold_native_views(None);
    window.frame(&scene).expect("a frame");
    assert_eq!(window.configured(), deep, "the last view went");
    assert_eq!(window.host.take_told_of_native_views(), []);
}

/// The window is told where its views stand before the frame's image is taken, and once whether
/// they are seen, after the present or in place of it, a panic included. Between the two nothing
/// moves, so a frame nobody sees moves no view.
///
/// Red-check: settle only a frame that presents, and the refused ones never do.
///
/// ```diff
/// --- a/crates/flui-engine/src/surface/slot/draw.rs
/// +++ b/crates/flui-engine/src/surface/slot/draw.rs
/// @@
/// -        let _settled = caught.contain(|| underway.settle_views(&*self.target, false));
/// ```
#[test]
fn every_announced_frame_settles_its_views_once() {
    let view = view_id();
    let scene = scene_of(view, TransformLayer::at_rest(scrolled()));
    let told = |presents_before| OfFrame {
        placed: vec![placed_where_scrolled(view)],
        surface_shows_them: true,
        presents_before,
    };
    for (acquire, is_presented) in [
        (ScriptedAcquire::Success, true),
        (ScriptedAcquire::Timeout, false),
        (ScriptedAcquire::Occluded, false),
        (ScriptedAcquire::Outdated, false),
        (ScriptedAcquire::Validation, false),
        (ScriptedAcquire::Lost, false),
    ] {
        let mut window = Window::new(vec![Opaque, PreMultiplied], acquire);
        window
            .host
            .hold_native_views(Some(NativeViewLayer::new(Upright)));
        let _answered = window.frame(&scene);
        assert_eq!(
            window.host.take_told_of_native_views(),
            [
                told(0),
                Settled {
                    presented: is_presented,
                    shown_before: usize::from(is_presented),
                }
            ],
            "{acquire:?}"
        );
    }

    let mut window = Window::new(vec![Opaque, PreMultiplied], ScriptedAcquire::Success);
    window
        .host
        .hold_native_views(Some(NativeViewLayer::new(Upright)));
    window.context.panic_in_next_frame();
    let mut caught = FirstPanic::new();
    let _drawn = caught.contain(|| window.frame(&scene));
    let payload = caught.into_payload().expect("the frame's panic");
    flui_foundation::panic::discard_payload(payload);
    let unseen = Settled {
        presented: false,
        shown_before: 0,
    };
    assert_eq!(window.host.take_told_of_native_views(), [told(0), unseen]);
}

/// A view is placed only where the frame leaves a hole for it: on a surface that shows what is
/// under it, given a transform its host can give a view, in a frame of the window's own.
#[test]
fn a_view_the_frame_cannot_show_is_not_placed() {
    let view = view_id();
    let upright = scene_of(view, TransformLayer::at_rest(scrolled()));
    let turned = scene_of(
        view,
        TransformLayer::at_rest(Matrix4::translation(9.0, 3.0, 0.0) * Matrix4::rotation_z(0.5)),
    );
    let mut opaque = Window::new(vec![Opaque], ScriptedAcquire::Success);
    let on_an_opaque_surface = |window: &Window| {
        let told: Vec<ToldOfNativeViews> = window.host.take_told_of_native_views();
        matches!(told.as_slice(), [OfFrame { placed, surface_shows_them: false, .. }, Settled { presented: true, .. }] if placed.is_empty())
    };
    let layer = NativeViewLayer::new(Upright);
    opaque.host.hold_native_views(Some(layer));
    opaque.frame(&upright).expect("a frame");
    assert!(on_an_opaque_surface(&opaque));
    opaque
        .host
        .hold_native_views(Some(layer.always_showing_alpha()));
    opaque.frame(&upright).expect("a frame");
    assert_eq!(opaque.placed(), [placed_where_scrolled(view)]);

    let mut window = Window::new(vec![Opaque, PreMultiplied], ScriptedAcquire::Success);
    window.host.hold_native_views(Some(layer));
    window.frame(&turned).expect("a frame");
    assert_eq!(window.placed(), [], "its host turns no view");
    window
        .host
        .hold_native_views(Some(NativeViewLayer::new(Affine)));
    window.frame(&turned).expect("a frame");
    assert_eq!(window.placed().len(), 1);

    window
        .context
        .render_immediate(window.slot, &upright, FontReset::Reset)
        .expect("a lent scene");
    assert_eq!(window.placed(), [], "a scene lent outside the frames");
}

/// A view a motion track moves stands where the presented frame draws its hole: the track is
/// sampled at the frame's time for both, with no frame of the application between.
#[test]
fn the_placement_is_of_the_presented_frame() {
    let start = TrackTime::from_nanos(5_000_000_000);
    let flight = Duration::from_millis(100);
    let moving = |to| {
        let track = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, flight, 0.0, to);
        MotionTrack::from(track.expect("a track"))
    };
    let track = TransformTrack::translation(moving(8.0), moving(4.0));
    let scene = scene_of(view_id(), TransformLayer::tracked(Matrix4::IDENTITY, track));
    let mut window = Window::new(vec![Opaque, PreMultiplied], ScriptedAcquire::Success);
    window
        .host
        .hold_native_views(Some(NativeViewLayer::new(Upright)));
    let mut corners = Vec::new();
    for at in [start, start.saturating_add(flight / 2), TrackTime::REST] {
        window.frame_at(&scene, at).expect("a frame");
        let placed = window.placed();
        let (x, y) = placed[0].transform.transform_point(0.0, 0.0);
        assert_eq!((placed[0].visible.left(), placed[0].visible.top()), (x, y));
        corners.push((x, y));
    }
    assert_eq!(corners, [(1.0, 2.0), (5.0, 4.0), (9.0, 6.0)]);
}

/// The view is brought onto the very pixels its hole takes
/// (`the_hole_of_a_view_between_pixels_is_whole`), cut to those its clips leave.
///
/// Red-check: settle the box by the whole way to it, and a view under a move stands a pixel beside
/// its hole.
///
/// ```diff
/// --- a/crates/flui-engine/src/painter/native_views.rs
/// +++ b/crates/flui-engine/src/painter/native_views.rs
/// @@
/// -                ctm.concat(&glam::DMat4::from_cols_array(&map.m), motion);
/// +                let _ = motion;
/// +                ctm.concat(&glam::DMat4::from_cols_array(&map.m), Motion::AtRest);
/// ```
#[test]
fn the_placement_is_on_the_pixels_of_the_hole() {
    let view = view_id();
    let mut window = Window::new(vec![Opaque, PreMultiplied], ScriptedAcquire::Success);
    window
        .host
        .hold_native_views(Some(NativeViewLayer::new(Upright)));
    for BetweenPixels {
        name,
        scene,
        stands,
        hole,
    } in scenes_between_pixels(view)
    {
        window.frame(&scene).expect("a frame");
        let [placed] = window.placed()[..] else {
            panic!("{name}: one view");
        };
        assert_eq!(placed.visible, hole, "{name}");
        let (right, bottom) = (placed.size.width, placed.size.height);
        let corners = [(0.0, 0.0), (right, bottom)].map(|(x, y)| {
            let (x, y) = placed.transform.transform_point(x, y);
            (snap(x), snap(y))
        });
        let wanted = [
            (stands.left(), stands.top()),
            (stands.right(), stands.bottom()),
        ];
        assert_eq!(corners, wanted, "{name}");
    }
}

/// While the window system shows nothing under the surface, a view leaves no hole, and once it
/// shows it again the hole is back: each change draws the whole frame, though the scene has not
/// changed.
#[test]
fn a_surface_that_is_covered_or_uncovered_draws_its_frame_anew() {
    let scene = scene_of(view_id(), TransformLayer::at_rest(scrolled()));
    let mut window = Window::new(vec![Opaque, PreMultiplied], ScriptedAcquire::Success);
    let layer = NativeViewLayer::new(Upright);
    window.host.hold_native_views(Some(layer));
    window.frame(&scene).expect("a frame");
    let mut unchanged = |layer: NativeViewLayer| {
        window.host.hold_native_views(Some(layer));
        (window.context)
            .render(
                window.slot,
                drawn_frame(),
                &scene,
                DamageRegion::Unchanged,
                TrackTime::REST,
            )
            .expect("a frame")
    };
    let answers = [layer, layer.covered(), layer.covered(), layer].map(&mut unchanged);
    use PresentOutcome::{NoDamage, Presented};
    assert_eq!(answers, [NoDamage, Presented, NoDamage, Presented]);
}

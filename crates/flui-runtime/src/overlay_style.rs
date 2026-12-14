//! The system-bar overlay style a presentation's content asks for.
//!
//! After each painted frame the presentation probes the composited scene at
//! the top edge of its window for an annotated
//! [`SystemUiOverlayStyle`]. The style travels with that frame to its sink and waits until it is on
//! screen, so a refused, deferred or withheld frame announces nothing, and is
//! delivered to the window's system chrome only when it differs from the last
//! delivery.
//! The native presentation detaching forgets the last delivery, so the next
//! frame after it attaches again resends.

use flui_foundation::panic::catch;
use std::cell::{Cell, RefCell};

use flui_foundation::geometry::Point;
use flui_layer::{AnnotationScratch, SceneVersion};
use flui_platform::{PlatformWindow, SystemUiOverlayStyle};

/// Coalesces per-frame overlay-style probes into changes for the platform.
#[derive(Debug, Default)]
pub(crate) struct OverlayStyleCoalescer {
    staged: Cell<Option<SystemUiOverlayStyle>>,
    delivered: Cell<Option<SystemUiOverlayStyle>>,
    /// The probe's working vector, kept between frames so a probe asks the
    /// heap for nothing once it holds room for the scene's effects.
    scratch: RefCell<AnnotationScratch>,
}

impl OverlayStyleCoalescer {
    /// Probe `scene` at the middle of the top edge of a `width`-wide window.
    /// A frame without an overlay annotation stages nothing and leaves the
    /// platform's current style alone.
    pub(crate) fn stage(&self, scene: &SceneVersion, width: f64) {
        let probe = Point::new(width * 0.5, 0.0);
        let found = scene
            .find_annotation_with::<SystemUiOverlayStyle>(probe, &mut self.scratch.borrow_mut());
        self.staged.set(found.map(|style| *style));
    }

    /// The style the last painted frame probed, taken when that frame is handed to its sink: it
    /// travels with the frame's record and is delivered only if that frame is shown.
    pub(crate) fn take_staged(&self) -> Option<SystemUiOverlayStyle> {
        self.staged.take()
    }

    /// Deliver `style`, the style of a frame now on screen, to `window` if it changed since the
    /// last delivery.
    pub(crate) fn deliver(&self, window: &dyn PlatformWindow, style: SystemUiOverlayStyle) {
        if self.delivered.get() == Some(style) {
            return;
        }
        // Without the capability nothing was delivered, so a backend that
        // gains it later still receives the current style.
        if let Some(chrome) = window.system_chrome() {
            // Recorded before the call, so a reentrant delivery of the same
            // style is a no-op; a panic restores the previous delivery, and the
            // next accepted frame with this style tries again.
            let previous = self.delivered.replace(Some(style));
            if let Err(payload) = catch(|| {
                chrome.set_overlay_style(style);
            }) {
                if self.delivered.get() == Some(style) {
                    self.delivered.set(previous);
                }
                payload.raise();
            }
        }
    }

    /// Forget the last delivery: the next probed style is sent again.
    pub(crate) fn forget_delivery(&self) {
        self.delivered.set(None);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::geometry::Rect;
    use flui_foundation::{RenderId, SurfaceGeneration};
    use flui_layer::{
        AnnotatedRegionLayer, BoundaryContent, Effect, SceneOp, SceneOwner, SceneVersion,
        SurfaceKey,
    };
    use flui_platform::SystemUiOverlayStyle;

    use super::OverlayStyleCoalescer;

    /// A scene whose only region holds `style` over `rect`.
    fn scene(rect: Rect<f64>, style: SystemUiOverlayStyle) -> SceneVersion {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let mut content = BoundaryContent::builder();
        content.push_effect(
            Effect::from(AnnotatedRegionLayer::new(rect, Arc::new(style))),
            RenderId::new(1),
            0,
        );
        content.pop_effect();
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        let surface = SurfaceKey {
            size: (200, 100),
            generation: SurfaceGeneration::ZERO,
        };
        drop(owner.apply(surface).expect("the frame applies"));
        owner.current().clone()
    }

    /// The probe reads the middle of the window's top edge: a region over the
    /// right half of a 200-wide window answers it, one over the left quarter
    /// does not.
    #[test]
    fn the_probe_reads_the_middle_of_the_top_edge() {
        let coalescer = OverlayStyleCoalescer::default();
        let right = scene(
            Rect::from_xywh(100.0, 0.0, 100.0, 10.0),
            SystemUiOverlayStyle::Light,
        );
        coalescer.stage(&right, 200.0);
        assert_eq!(coalescer.take_staged(), Some(SystemUiOverlayStyle::Light));
        let left = scene(
            Rect::from_xywh(0.0, 0.0, 50.0, 10.0),
            SystemUiOverlayStyle::Dark,
        );
        coalescer.stage(&left, 200.0);
        assert_eq!(coalescer.take_staged(), None);
    }
}

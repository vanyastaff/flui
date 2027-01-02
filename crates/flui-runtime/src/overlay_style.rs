//! The system-bar overlay style a presentation's content asks for.
//!
//! After each painted frame the presentation probes the composited scene for an
//! annotated [`SystemUiOverlayStyle`] in the middle of its window's top edge, for the
//! status bar, and of its bottom edge, for the navigation bar. The styles travel with
//! that frame to its sink and wait until it is on screen, so a refused, deferred or
//! withheld frame announces nothing, and each is delivered to the window's system
//! chrome only when it differs from the last delivery for its bar.
//! The native presentation detaching forgets the last deliveries, so the next
//! frame after it attaches again resends.

use std::cell::{Cell, RefCell};

use flui_foundation::geometry::{Point, Size};
use flui_foundation::panic::{FirstPanic, catch};
use flui_layer::{AnnotationScratch, SceneVersion};
use flui_platform::{PlatformSystemChrome, PlatformWindow, SystemBar, SystemUiOverlayStyle};

/// The style a painted frame has under each system bar; none where it names
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayStyles {
    status: Option<SystemUiOverlayStyle>,
    navigation: Option<SystemUiOverlayStyle>,
}

/// What a bar's chrome holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarStyle {
    /// Not known: the chrome detached.
    Unknown,
    /// This, told last; no style is what a chrome starts with.
    Style(Option<SystemUiOverlayStyle>),
}

impl Default for BarStyle {
    fn default() -> Self {
        Self::Style(None)
    }
}

/// Coalesces per-frame overlay-style probes into changes for the platform.
#[derive(Debug, Default)]
pub(crate) struct OverlayStyleCoalescer {
    staged: Cell<Option<OverlayStyles>>,
    status: Cell<BarStyle>,
    navigation: Cell<BarStyle>,
    /// The probe's working vectors, kept between frames so a probe asks the
    /// heap for nothing once they hold room for the depth of the scene.
    scratch: RefCell<AnnotationScratch>,
}

impl OverlayStyleCoalescer {
    /// Probe `scene` at the middle of the top and of the bottom edge of a window
    /// of `size`. A bar whose edge has no overlay annotation goes back to its
    /// host's own icons.
    pub(crate) fn stage(&self, scene: &SceneVersion, size: Size<f64>) {
        let mut scratch = self.scratch.borrow_mut();
        let mut probe = |y: f64| {
            let at = Point::new(size.width * 0.5, y);
            let found = scene.find_annotation_with::<SystemUiOverlayStyle>(at, &mut scratch);
            found.map(|style| *style)
        };
        let styles = OverlayStyles {
            status: probe(0.0),
            // Half a pixel inside, for a page that ends a hair short of its window.
            navigation: probe((size.height - 0.5).max(0.0)),
        };
        self.staged.set(Some(styles));
    }

    /// The styles the last painted frame probed, taken when that frame is handed to its sink: they
    /// travel with the frame's record and are delivered only if that frame is shown.
    pub(crate) fn take_staged(&self) -> Option<OverlayStyles> {
        self.staged.take()
    }

    /// Deliver `styles`, those of a frame now on screen, to `window`: each that changed since the
    /// last delivery for its bar.
    pub(crate) fn deliver(&self, window: &dyn PlatformWindow, styles: OverlayStyles) {
        // Without the capability nothing was delivered, so a backend that
        // gains it later still receives the current styles.
        let Some(chrome) = window.system_chrome() else {
            return;
        };
        let bars = [
            (SystemBar::Status, styles.status, &self.status),
            (SystemBar::Navigation, styles.navigation, &self.navigation),
        ];
        // One bar's panic leaves the other its style.
        let mut held = FirstPanic::new();
        for (bar, style, delivered) in bars {
            held.contain(|| deliver_changed(&*chrome, bar, style, delivered));
        }
        held.resume();
    }

    /// Forget the last deliveries: the next probed styles are sent again.
    pub(crate) fn forget_delivery(&self) {
        self.status.set(BarStyle::Unknown);
        self.navigation.set(BarStyle::Unknown);
    }
}

/// Hand `chrome` the `style` of `bar`, unless it was `delivered` last.
fn deliver_changed(
    chrome: &dyn PlatformSystemChrome,
    bar: SystemBar,
    style: Option<SystemUiOverlayStyle>,
    delivered: &Cell<BarStyle>,
) {
    if delivered.get() == BarStyle::Style(style) {
        return;
    }
    // Recorded before the call, so a reentrant delivery of the same
    // style is a no-op; a panic restores the previous delivery, and the
    // next accepted frame with this style tries again.
    let previous = delivered.replace(BarStyle::Style(style));
    if let Err(payload) = catch(|| chrome.set_overlay_style(bar, style)) {
        if delivered.get() == BarStyle::Style(style) {
            delivered.set(previous);
        }
        payload.raise();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::geometry::{Rect, Size};
    use flui_foundation::{RenderId, SurfaceGeneration};
    use flui_layer::{
        AnnotatedRegionLayer, BoundaryContent, EffectLayer, SceneOp, SceneOwner, SceneVersion,
        SurfaceKey,
    };
    use flui_platform::SystemUiOverlayStyle;

    use super::{OverlayStyleCoalescer, OverlayStyles};

    /// A scene whose only region holds `style` over `rect`.
    fn scene(rect: Rect<f64>, style: SystemUiOverlayStyle) -> SceneVersion {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(AnnotatedRegionLayer::new(rect, Arc::new(style))),
            RenderId::new(1),
            0,
        );
        content.pop_effect();
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        let surface = SurfaceKey::new((200, 100), SurfaceGeneration::ZERO);
        drop(owner.apply(surface).expect("the frame applies"));
        owner.current().clone()
    }

    /// Each bar reads the middle of its own edge of a 200 by 100 window: a region
    /// over the right half of it answers, one over the left quarter does not, and
    /// one along an edge says nothing of the other.
    #[test]
    fn a_bar_reads_the_middle_of_its_own_edge() {
        use SystemUiOverlayStyle::{Dark, Light};
        for (region, status, navigation) in [
            (Rect::from_xywh(100.0, 0.0, 100.0, 10.0), Some(Light), None),
            (Rect::from_xywh(100.0, 90.0, 100.0, 9.8), None, Some(Light)),
            (
                Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
                Some(Light),
                Some(Light),
            ),
        ] {
            let coalescer = OverlayStyleCoalescer::default();
            coalescer.stage(&scene(region, Light), Size::new(200.0, 100.0));
            let expected = OverlayStyles { status, navigation };
            assert_eq!(coalescer.take_staged(), Some(expected), "{region:?}");
        }
        let coalescer = OverlayStyleCoalescer::default();
        let left = scene(Rect::from_xywh(0.0, 0.0, 50.0, 100.0), Dark);
        coalescer.stage(&left, Size::new(200.0, 100.0));
        let none = OverlayStyles {
            status: None,
            navigation: None,
        };
        assert_eq!(coalescer.take_staged(), Some(none));
    }
}

//! The overlay style a presentation's frames annotate at the window's edges
//! reaches the window's system chrome once per change and bar, only for frames the
//! sink accepted, and again after the native presentation detaches.

use flui_platform::{PlatformSystemChrome, SystemBar, SystemUiOverlayStyle};
use flui_view::Signal;
use flui_widgets::{AnnotatedRegion, Column, Expanded};

use super::*;

/// The value of [`Styled`] whose content names no style.
const UNNAMED: u32 = 9;

/// Records each style; panics instead, once, while `fail_next` is set.
#[derive(Default)]
struct RecordingChrome(
    std::cell::RefCell<Vec<(SystemBar, Option<SystemUiOverlayStyle>)>>,
    std::cell::Cell<bool>,
);

impl PlatformSystemChrome for RecordingChrome {
    fn set_overlay_style(&self, bar: SystemBar, style: Option<SystemUiOverlayStyle>) {
        if self.1.replace(false) {
            std::panic::panic_any("chrome failed");
        }
        self.0.borrow_mut().push((bar, style));
    }
}

/// The top of the window annotated with the style `scene` selects: `1` is light, [`UNNAMED`] none and
/// anything else dark; the value also sizes the content, so equal styles can
/// still repaint.
#[derive(Clone)]
struct Styled {
    scene: Signal<u32>,
}

impl flui_view::View for Styled {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for Styled {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let scene = self.scene.get(ctx);
        let style = if scene == 1 {
            SystemUiOverlayStyle::Light
        } else {
            SystemUiOverlayStyle::Dark
        };
        // As wide as the window allows and at its top, so it lies under the status bar alone.
        let strip = SizedBox::new(f64::INFINITY, 40.0 + f64::from(scene));
        Column::new(vec![if scene == UNNAMED {
            strip.boxed()
        } else {
            AnnotatedRegion::new(style, strip).boxed()
        }])
    }
}

/// The presentation holds its window weakly, as a backend owns it; the test
/// keeps it alive in the fixture.
struct Fixture {
    ui_runtime: UiRuntime,
    chrome: Rc<RecordingChrome>,
    scene: Signal<u32>,
    writer: flui_view::WriterSource,
    window: Rc<dyn flui_platform::PlatformWindow>,
}

fn styled_runtime() -> Fixture {
    fixture(|scene| Styled { scene })
}

fn fixture<V: flui_view::View + Clone>(page: impl FnOnce(Signal<u32>) -> V) -> Fixture {
    let chrome = Rc::new(RecordingChrome::default());
    let window: Rc<dyn flui_platform::PlatformWindow> = Rc::new(
        flui_platform::testing::MockWindow::new()
            .focused(true)
            .with_system_chrome(Rc::clone(&chrome) as Rc<dyn PlatformSystemChrome>),
    );
    let ui_runtime = UiRuntime::for_test_with_window(Rc::clone(&window));
    let graph = ui_runtime
        .presentation_widgets_for_test(ui_runtime.presentation_id())
        .with_build_owner(|owner| owner.signal_graph().clone());
    let scene = graph.signal(0_u32);
    let writer = ui_runtime
        .presentation_widgets_for_test(ui_runtime.presentation_id())
        .with_build_owner(flui_view::__runtime::BuildOwner::writer_source);
    ui_runtime
        .attach_root_widget(&page(scene))
        .expect("root attaches");
    Fixture {
        ui_runtime,
        chrome,
        scene,
        writer,
        window,
    }
}

/// What the status bar was told, the one bar the page of [`Styled`] lies under.
fn delivered(chrome: &RecordingChrome) -> Vec<Option<SystemUiOverlayStyle>> {
    chrome
        .0
        .borrow()
        .iter()
        .filter_map(|&(bar, style)| {
            if bar == SystemBar::Status {
                return Some(style);
            }
            assert_eq!(style, None, "{bar:?}");
            None
        })
        .collect()
}

/// A page with a dark box under the status bar and a light one under the
/// navigation bar; the value sizes both, so every write repaints.
#[derive(Clone)]
struct BothEdges {
    scene: Signal<u32>,
}

impl flui_view::View for BothEdges {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for BothEdges {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        use SystemUiOverlayStyle::{Dark, Light};
        let strip = SizedBox::new(f64::INFINITY, 40.0 + f64::from(self.scene.get(ctx)));
        Column::new((
            AnnotatedRegion::new(Light, strip.clone()),
            Expanded::new(SizedBox::expand()),
            AnnotatedRegion::new(Dark, strip),
        ))
    }
}

/// Each bar hears the style at its own edge, once, and a bar whose chrome
/// panicked keeps nothing from the other: only its own style is sent again.
pub(crate) fn each_bar_hears_its_own_edge() {
    let Fixture {
        ui_runtime,
        chrome,
        scene,
        writer,
        window: _window,
    } = fixture(|scene| BothEdges { scene });
    let status = (SystemBar::Status, Some(SystemUiOverlayStyle::Light));
    let navigation = (SystemBar::Navigation, Some(SystemUiOverlayStyle::Dark));
    let mut sink = ScriptedSink::always_presents();
    chrome.1.set(true);
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ui_runtime.render_frame(&mut sink);
    }))
    .expect_err("the chrome's panic propagates");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"chrome failed"));
    assert_eq!(*chrome.0.borrow(), [navigation]);
    for size in [2, 3] {
        writer.write(|ctx| scene.set(ctx, size)).expect("write");
        ui_runtime.render_frame(&mut sink);
        assert_eq!(*chrome.0.borrow(), [navigation, status], "{size}");
    }
}

/// Each change is delivered once; repainting the same style is not.
pub(crate) fn each_style_change_is_delivered_once() {
    use SystemUiOverlayStyle::{Dark, Light};
    let Fixture {
        ui_runtime,
        chrome,
        scene,
        writer,
        window: _window,
    } = styled_runtime();
    let mut sink = ScriptedSink::always_presents();
    ui_runtime.render_frame(&mut sink);
    assert_eq!(delivered(&chrome), [Some(Dark)]);
    ui_runtime.render_frame(&mut sink);
    writer.write(|ctx| scene.set(ctx, 2)).expect("write");
    ui_runtime.render_frame(&mut sink);
    assert_eq!(
        delivered(&chrome),
        [Some(Dark)],
        "an equal style repaints silently"
    );
    writer.write(|ctx| scene.set(ctx, 1)).expect("write");
    ui_runtime.render_frame(&mut sink);
    assert_eq!(delivered(&chrome), [Some(Dark), Some(Light)]);
    for size in [UNNAMED, UNNAMED, 1] {
        writer.write(|ctx| scene.set(ctx, size)).expect("write");
        ui_runtime.render_frame(&mut sink);
    }
    assert_eq!(
        delivered(&chrome),
        [Some(Dark), Some(Light), None, Some(Light)],
        "a page that names no style gives the bar back to its host"
    );
}

/// A frame the screen never showed — refused, or accepted but withheld by the
/// surface — announces nothing; the retry that is shown does.
pub(crate) fn a_refused_frame_announces_nothing() {
    use crate::sink::SubmitVerdict::{NotShown, Retry};
    for verdict in [Retry, NotShown] {
        let Fixture {
            ui_runtime,
            chrome,
            window: _window,
            ..
        } = styled_runtime();
        let mut sink = ScriptedSink::fails_once_then_presents(verdict);
        ui_runtime.render_frame(&mut sink);
        assert_eq!(
            delivered(&chrome),
            [],
            "{verdict:?}: the frame was never shown"
        );
        ui_runtime.render_frame(&mut sink);
        assert_eq!(
            delivered(&chrome),
            [Some(SystemUiOverlayStyle::Dark)],
            "{verdict:?}"
        );
    }
}

/// Detaching the native presentation forgets the last delivery, so the next
/// frame resends even an unchanged style.
pub(crate) fn a_detached_presentation_resends_its_style() {
    use flui_platform::WindowExecutionState::{Detached, Running};
    let Fixture {
        ui_runtime,
        chrome,
        scene,
        writer,
        window: _window,
    } = styled_runtime();
    let mut sink = ScriptedSink::always_presents();
    ui_runtime.render_frame(&mut sink);
    let id = ui_runtime.presentation_id();
    ui_runtime.synchronize_window_snapshot(id, Detached, true, true);
    ui_runtime.synchronize_window_snapshot(id, Running, true, true);
    writer.write(|ctx| scene.set(ctx, 2)).expect("write");
    ui_runtime.render_frame(&mut sink);
    assert_eq!(delivered(&chrome), [Some(SystemUiOverlayStyle::Dark); 2]);
    ui_runtime.synchronize_window_snapshot(id, Detached, true, true);
    ui_runtime.synchronize_window_snapshot(id, Running, true, true);
    writer.write(|ctx| scene.set(ctx, UNNAMED)).expect("write");
    ui_runtime.render_frame(&mut sink);
    assert_eq!(
        delivered(&chrome).last(),
        Some(&None),
        "a chrome that kept the old style hears that there is none"
    );
}

/// A chrome callback that panics leaves the style undelivered: the panic
/// propagates, and the next accepted frame with the same style retries it.
pub(crate) fn a_panicking_chrome_is_retried_on_the_next_frame() {
    let Fixture {
        ui_runtime,
        chrome,
        scene,
        writer,
        window: _window,
    } = styled_runtime();
    chrome.1.set(true);
    let mut sink = ScriptedSink::always_presents();
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ui_runtime.render_frame(&mut sink);
    }))
    .expect_err("the chrome's panic propagates");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"chrome failed"));
    assert_eq!(delivered(&chrome), []);
    // An equal style: only the retry can deliver it.
    writer.write(|ctx| scene.set(ctx, 2)).expect("write");
    ui_runtime.render_frame(&mut sink);
    assert_eq!(delivered(&chrome), [Some(SystemUiOverlayStyle::Dark)]);
}

/// A queued frame announces the style it was painted with when it settles shown, never the
/// style of a frame painted after it, and a later frame that is never shown announces nothing.
pub(crate) fn a_queued_frame_announces_the_style_it_was_painted_with() {
    use crate::sink::{FrameSettlement, Settled, SubmitVerdict};
    let Fixture {
        mut ui_runtime,
        chrome,
        scene,
        writer,
        window: _window,
    } = styled_runtime();
    let mut sink = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    ui_runtime.render_frame(&mut sink);
    writer.write(|ctx| scene.set(ctx, 1)).expect("write");
    ui_runtime.render_frame(&mut sink);
    let [dark, light] = sink.epochs[..] else {
        panic!("two frames were queued, got {:?}", sink.epochs);
    };
    assert_eq!(delivered(&chrome), [], "nothing is on screen yet");
    let address = flui_foundation::PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.presentation_id(),
    };
    assert_eq!(
        ui_runtime.settle_frame(FrameSettlement::new(
            address,
            dark,
            SubmitVerdict::Presented
        )),
        Settled::Applied
    );
    assert_eq!(
        delivered(&chrome),
        [Some(SystemUiOverlayStyle::Dark)],
        "the settled frame's own style"
    );
    assert_eq!(
        ui_runtime.settle_frame(FrameSettlement::new(
            address,
            light,
            SubmitVerdict::NotShown
        )),
        Settled::Applied
    );
    assert_eq!(
        delivered(&chrome),
        [Some(SystemUiOverlayStyle::Dark)],
        "the light frame was never shown"
    );
}

/// A hover refresh panic after `mark_rendered()` must still deliver staged system-bar overlay
/// styles and arm the animation continuation wake before resuming the hover panic.
pub(crate) fn a_hover_panic_still_delivers_overlay_style_and_animation_wake() {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerEvent, PointerKind, make_move_event_for_id};
    use flui_interaction::ids::InputSurface;
    use flui_platform::PlatformInput;
    use flui_widgets::MouseRegion;

    #[derive(Clone)]
    struct StyledWithPanickingHover {
        scene: Signal<u32>,
        panic_on_enter: Rc<Cell<bool>>,
    }

    impl flui_view::View for StyledWithPanickingHover {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateless(self)
        }
    }

    impl StatelessView for StyledWithPanickingHover {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            let scene = self.scene.get(ctx);
            let style = if scene == 1 {
                SystemUiOverlayStyle::Light
            } else {
                SystemUiOverlayStyle::Dark
            };
            let panic_on_enter = Rc::clone(&self.panic_on_enter);
            let content = if scene == 1 {
                MouseRegion::new()
                    .on_enter(move |_, _, _| {
                        assert!(!panic_on_enter.get(), "hover enter failed");
                    })
                    .child(SizedBox::new(f64::INFINITY, 41.0))
                    .boxed()
            } else {
                SizedBox::new(f64::INFINITY, 40.0).boxed()
            };
            Column::new(vec![AnnotatedRegion::new(style, content).boxed()])
        }
    }

    let panic_on_enter = Rc::new(Cell::new(false));
    let flag = Rc::clone(&panic_on_enter);
    let Fixture {
        ui_runtime,
        chrome,
        scene,
        writer,
        window: _window,
    } = fixture(move |scene| StyledWithPanickingHover {
        scene,
        panic_on_enter: flag,
    });
    let mut sink = ScriptedSink::always_presents();
    let id = ui_runtime.presentation_id();
    ui_runtime.enter(|ui_runtime| {
        assert!(ui_runtime.render_frame(&mut sink));
    });
    assert_eq!(delivered(&chrome), [Some(SystemUiOverlayStyle::Dark)]);

    // Park a stationary mouse pointer inside the top strip.
    let mut moved = make_move_event_for_id(
        flui_interaction::ids::PointerId::try_from(4_u64).expect("nonzero"),
        Offset::new(10.0, 10.0),
        PointerKind::Mouse,
    )
    .expect("finite position");
    let PointerEvent::Move(update) = &mut moved else {
        unreachable!("move helper builds a move")
    };
    update.buttons = flui_interaction::events::pointer::PointerButtons::NONE;
    ui_runtime.enter(|ui_runtime| {
        ui_runtime.handle_input_on(id, InputSurface::Window, PlatformInput::Pointer(moved));
    });

    // Keep an animation controller running across the next frame.
    let owner = flui_animation::AnimationController::builder(std::time::Duration::from_secs(1))
        .build_on(Some(&ui_runtime.vsync()));
    let controller = owner.controller();
    controller.forward().expect("fresh controller forwards");

    // Switch to the Light scene, which mounts the panicking MouseRegion under the stationary mouse.
    panic_on_enter.set(true);
    writer.write(|ctx| scene.set(ctx, 1)).expect("write");
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut sink))
    }));
    let payload = outcome.expect_err("hover enter panic still propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(&*payload),
        Some("hover enter failed")
    );
    assert_eq!(
        delivered(&chrome),
        [
            Some(SystemUiOverlayStyle::Dark),
            Some(SystemUiOverlayStyle::Light),
        ],
        "staged overlay style must still be delivered after mark_rendered despite a hover panic"
    );
    assert!(
        ui_runtime.needs_redraw(),
        "running controller must still schedule its continuation frame despite a hover panic"
    );
    let _ = controller.stop();
}

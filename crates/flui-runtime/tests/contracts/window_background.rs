//! What a window's frames clear to (ADR-0469 §1): the scene a presentation
//! publishes carries the window's colour and its backdrop, and a change of
//! either asks for the frame that publishes it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use flui_foundation::PresentationAddress;
use flui_foundation::geometry::Size;
use flui_layer::{DamageRegion, FullReason, SceneBackground, ScenePublication};
use flui_painting::styling::{Color, OpaqueColor};
use flui_runtime::owner::WindowObservation;
use flui_runtime::sink::{FrameSink, SubmitVerdict};
use flui_runtime::ui_runtime::{RuntimeHostServices, UiRuntime};

/// A window whose snapshot reports the backdrop the test sets.
struct BackdropWindow {
    backdrop: Cell<bool>,
    capabilities: flui_platform::WindowCapabilities,
}

/// [`BackdropWindow`] shared with the test that sets its backdrop.
struct SharedBackdrop(Rc<BackdropWindow>);

impl flui_platform::WindowControl for SharedBackdrop {
    fn state(&self) -> flui_platform::WindowState {
        let size = Size::new(40.0, 40.0);
        let mut state = flui_platform::WindowState::new(
            flui_platform::WindowGeometry::try_new(None, size).expect("a finite rectangle"),
            flui_platform::WindowExtent::try_new(size).expect("a finite size"),
        )
        .with_backdrop(self.0.backdrop.get());
        state.capabilities = self.0.capabilities;
        state
    }

    fn submit(
        &self,
        command: flui_platform::WindowCommand,
    ) -> Result<(), flui_platform::SubmitError> {
        command.admit(&self.0.capabilities).map(drop)?;
        Ok(())
    }

    fn request_close(&self, _asker: flui_platform::CloseAsker) {}
}

/// Keeps what each frame published.
#[derive(Default)]
struct Published(Rc<RefCell<Vec<(SceneBackground, DamageRegion)>>>);

impl FrameSink for Published {
    fn surface_size(&mut self) -> (u32, u32) {
        (40, 40)
    }

    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        publication: ScenePublication,
    ) -> SubmitVerdict {
        self.0
            .borrow_mut()
            .push((publication.scene.background(), publication.damage));
        SubmitVerdict::Presented
    }
}

/// An idle window whose backdrop turns on, then whose colour changes,
/// presents a new full frame each time with no other input: the change asks
/// for the frame, and the frame clears to the new background over the whole
/// window.
#[test]
fn background_change_publishes_and_damages_whole_frame() {
    let window = Rc::new(flui_platform::testing::MockWindow::over(Rc::clone(
        crate::owner_publication::window().window(),
    )));
    let mut runtime = UiRuntime::try_new(
        flui_runtime::presentation::PresentationWindow::new(window.clone(), None)
            .with_background(OpaqueColor::BLACK),
        1.0,
        RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    let control = Rc::new(BackdropWindow {
        backdrop: Cell::new(false),
        capabilities: flui_platform::WindowCapabilities::NONE
            .publish()
            .expect("the process has publications left"),
    });
    let source = flui_view::__runtime::WindowSource::new(SharedBackdrop(Rc::clone(&control)));
    let handle = source.handle();
    let id = runtime.presentation_id();
    assert!(runtime.install_window(id, source));
    runtime
        .attach_root_widget(&flui_widgets::ColoredBox::new(Color::RED))
        .expect("mount");
    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: id,
    };
    let published = Published::default();
    let frames = Rc::clone(&published.0);
    let mut sink = published;
    let mut pump = |runtime: &mut UiRuntime| {
        let _ = runtime.pump(
            &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
            &mut sink,
        );
    };
    pump(&mut runtime);
    assert_eq!(
        frames.borrow().last().map(|(background, _)| *background),
        Some(SceneBackground::Opaque(OpaqueColor::BLACK)),
        "the first frame clears to the colour the window opened with"
    );
    pump(&mut runtime);
    let settled = frames.borrow().len();
    assert!(!runtime.has_pending_tree_work(), "the window is idle");

    // The backdrop turns on: the published snapshot asks for a frame.
    let asked = window.redraw_requests();
    control.backdrop.set(true);
    runtime.apply_window_observation(address, WindowObservation::State, &|_| {});
    assert!(
        window.redraw_requests() > asked,
        "a backdrop that turns on asks for a frame"
    );
    assert!(
        runtime.has_pending_tree_work(),
        "a runner that gates on tree work runs the frame the background owes"
    );
    pump(&mut runtime);
    assert_eq!(
        frames.borrow()[settled..].to_vec(),
        [(
            SceneBackground::Transparent {
                fallback: OpaqueColor::BLACK
            },
            DamageRegion::Full(FullReason::BackgroundChanged),
        )],
        "the backdrop's frame clears the whole window to transparent"
    );

    // The colour changes through the handle.
    let asked = window.redraw_requests();
    handle
        .set_background(OpaqueColor::WHITE)
        .expect("an open window");
    assert!(
        window.redraw_requests() > asked,
        "a colour change asks for a frame"
    );
    assert!(runtime.has_pending_tree_work());
    pump(&mut runtime);
    assert!(
        !runtime.has_pending_tree_work(),
        "the frame that published the background owes nothing more"
    );
    assert_eq!(
        frames.borrow().last().copied(),
        Some((
            SceneBackground::Transparent {
                fallback: OpaqueColor::WHITE
            },
            DamageRegion::Full(FullReason::BackgroundChanged),
        )),
        "the colour's frame carries the new fallback"
    );
    assert_eq!(
        runtime.scene_background(runtime.presentation_id()),
        Some(SceneBackground::Transparent {
            fallback: OpaqueColor::WHITE
        }),
        "a host reads what the window's frames clear to"
    );
}

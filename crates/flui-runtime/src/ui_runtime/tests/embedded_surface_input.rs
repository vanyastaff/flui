//! An embedded surface shows a subtree of its presentation's render tree:
//! its pointer input, and the hover refresh after each frame, hit-test that
//! subtree from its root, in the root's local coordinates (ADR-0207 §5).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_interaction::events::{PointerEvent, PointerKind, make_down_event, make_up_event};
use flui_interaction::ids::InputSurface;
use flui_interaction::pointer::{HitTestBehavior, HitTestResult};
use flui_painting::Alignment;
use flui_view::{Signal, SignalError};
use flui_widgets::{Align, Listener, MouseRegion, Padding, SizedBox};

use super::*;
use crate::renderer_binding::ViewHitTest;

/// Where the embedded subtree's root stands in the window.
const INSET: f64 = 50.0;

/// What reached the scene's listeners and its region.
#[derive(Default)]
struct SceneLog {
    window_downs: Cell<usize>,
    subtree_downs: Cell<usize>,
    hover: RefCell<Vec<&'static str>>,
}

/// An opaque listener over the whole window, and inset by [`INSET`] an
/// opaque 80x80 listener, the subtree an embedded surface shows. Inside it a
/// 20x20 mouse region stands `shift` logical pixels from its left edge.
#[derive(Clone)]
struct Scene {
    shift: Signal<u32>,
    log: Rc<SceneLog>,
}

impl flui_view::View for Scene {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for Scene {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let shift = f64::from(self.shift.get(ctx));
        let (window, subtree) = (Rc::clone(&self.log), Rc::clone(&self.log));
        let (enter, exit) = (Rc::clone(&self.log), Rc::clone(&self.log));
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(move |_, _| window.window_downs.set(window.window_downs.get() + 1))
            .child(
                Padding::only(INSET, INSET, 0.0, 0.0).child(
                    Align::new(Alignment::TOP_LEFT).child(
                        Listener::new()
                            .behavior(HitTestBehavior::Opaque)
                            .on_pointer_down(move |_, _| {
                                subtree.subtree_downs.set(subtree.subtree_downs.get() + 1);
                            })
                            .child(
                                SizedBox::new(80.0, 80.0).child(
                                    Align::new(Alignment::TOP_LEFT).child(
                                        Padding::only(shift, 0.0, 0.0, 0.0).child(
                                            MouseRegion::new()
                                                .on_enter(move |_, _, _| {
                                                    enter.hover.borrow_mut().push("enter");
                                                })
                                                .on_exit(move |_, _, _| {
                                                    exit.hover.borrow_mut().push("exit");
                                                })
                                                .child(SizedBox::new(20.0, 20.0)),
                                        ),
                                    ),
                                ),
                            ),
                    ),
                ),
            )
    }
}

/// The scene mounted on a shown, running, focused primary window and
/// committed, with its signal and its graph.
fn scene_runtime() -> (UiRuntime, PresentationId, Signal<u32>, Rc<SceneLog>) {
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    let shift = ui_runtime
        .presentation_widgets_for_test(id)
        .with_build_owner(|owner| owner.signal_graph().clone())
        .signal(0_u32);
    let log = Rc::new(SceneLog::default());
    ui_runtime
        .attach_root_widget(&Scene {
            shift,
            log: Rc::clone(&log),
        })
        .expect("root attaches");
    ui_runtime.synchronize_window_snapshot(
        id,
        flui_platform::WindowExecutionState::Running,
        true,
        true,
    );
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut ScriptedSink::always_presents()));
    (ui_runtime, id, shift, log)
}

/// The render ids of the window's listener and of the inset one, read from
/// the window's hit path through the inset listener.
fn listener_roots(ui_runtime: &UiRuntime, id: PresentationId) -> (RenderId, RenderId) {
    let presentation = ui_runtime.presentations.get(id).expect("installed");
    let mut result = HitTestResult::new();
    let ViewHitTest::Answered { panic: None } = presentation.renderer().hit_test(
        &mut result,
        Offset::new(INSET + 10.0, INSET + 10.0),
        PointerKind::Touch,
    ) else {
        panic!("the committed tree answers without a panic");
    };
    let listeners: Vec<RenderId> = result
        .path()
        .iter()
        .filter(|entry| entry.pointer_target.is_some())
        .map(|entry| entry.target)
        .collect();
    let [subtree, window] = listeners[..] else {
        panic!("the path holds the inset listener, then the window's: {listeners:?}");
    };
    (window, subtree)
}

/// A touch tap at `position` on `surface` of `id`'s window.
fn tap(ui_runtime: &UiRuntime, id: PresentationId, surface: InputSurface, position: Offset) {
    for event in [
        make_down_event(position, PointerKind::Touch).expect("finite test position"),
        make_up_event(position, PointerKind::Touch).expect("finite test position"),
    ] {
        ui_runtime.enter(|ui_runtime| {
            ui_runtime.handle_input_on(id, surface, PlatformInput::Pointer(event));
        });
    }
}

fn downs(log: &SceneLog) -> (usize, usize) {
    (log.window_downs.get(), log.subtree_downs.get())
}

/// A press at `p` on an embedded surface reaches what the subtree it shows
/// has at `p` in its root's coordinates, not what the window has at `p`. A
/// rebound surface hits its new subtree, and a released or never bound one
/// hits nothing.
pub(crate) fn a_press_on_an_embedded_surface_hits_the_subtree_it_shows() {
    let (ui_runtime, id, _shift, log) = scene_runtime();
    let (window_root, subtree_root) = listener_roots(&ui_runtime, id);
    let at = Offset::new(10.0, 10.0);

    tap(&ui_runtime, id, InputSurface::Window, at);
    assert_eq!(downs(&log), (1, 0), "the window has its own listener at p");

    let surface = ui_runtime
        .embed_surface(id, subtree_root)
        .expect("the presentation mints a surface");
    tap(&ui_runtime, id, surface, at);
    assert_eq!(
        downs(&log),
        (1, 1),
        "p on the surface is p in the inset listener's coordinates"
    );

    let InputSurface::Embedded(embedded) = surface else {
        panic!("embed_surface mints an embedded surface");
    };
    ui_runtime
        .rebind_surface(id, embedded, window_root)
        .expect("the surface is bound");
    tap(
        &ui_runtime,
        id,
        surface,
        Offset::new(INSET + 10.0, INSET + 10.0),
    );
    assert_eq!(
        downs(&log),
        (2, 2),
        "a surface rebound to the window's root walks the whole tree"
    );

    ui_runtime
        .release_surface(id, embedded)
        .expect("the surface is bound");
    tap(&ui_runtime, id, surface, at);
    assert_eq!(downs(&log), (2, 2), "a released surface hits nothing");
    assert_eq!(
        ui_runtime.rebind_surface(id, embedded, subtree_root),
        Err(EmbedSurfaceError::UnboundSurface(embedded)),
        "a released surface is not bound again"
    );

    let unbound = ui_runtime
        .presentations
        .get(id)
        .expect("installed")
        .gestures()
        .embed_surface()
        .expect("the binding mints an identity");
    tap(&ui_runtime, id, unbound, at);
    assert_eq!(downs(&log), (2, 2), "a surface with no root hits nothing");
}

/// A still mouse over a region on an embedded surface exits it once a frame
/// moves the region from under it, with no motion in between.
pub(crate) fn a_still_mouse_on_an_embedded_surface_exits_a_region_a_frame_moves_away() {
    let (ui_runtime, id, shift, log) = scene_runtime();
    let (_, subtree_root) = listener_roots(&ui_runtime, id);
    let surface = ui_runtime
        .embed_surface(id, subtree_root)
        .expect("the presentation mints a surface");
    let mut hover = flui_interaction::events::make_move_event_for_id(
        flui_interaction::ids::PointerId::try_from(3_u64).expect("nonzero"),
        Offset::new(10.0, 10.0),
        PointerKind::Mouse,
    )
    .expect("finite test position");
    let PointerEvent::Move(update) = &mut hover else {
        unreachable!("the move helper builds a move")
    };
    update.buttons = flui_interaction::events::pointer::PointerButtons::NONE;
    ui_runtime.enter(|ui_runtime| {
        ui_runtime.handle_input_on(id, surface, PlatformInput::Pointer(hover));
    });
    ui_runtime
        .presentations
        .get(id)
        .expect("installed")
        .gestures()
        .flush_pending_moves();
    assert_eq!(
        *log.hover.borrow(),
        ["enter"],
        "the mouse hovers the region"
    );

    let (tx, rx) = mpsc::channel::<Result<(), SignalError>>();
    ui_runtime
        .command_sender()
        .send_signal_write(shift.detach(), move |signal, ctx| {
            tx.send(signal.set(ctx, 40)).expect("test receiver alive");
        })
        .expect("send");
    let _ = ui_runtime.drain_commands();
    assert_eq!(rx.try_recv().expect("the write ran"), Ok(()));
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut ScriptedSink::always_presents()));
    assert_eq!(
        *log.hover.borrow(),
        ["enter", "exit"],
        "the frame's hover refresh probes the surface's tree and exits the region"
    );
}

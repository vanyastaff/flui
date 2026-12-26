//! An embedded surface shows a subtree of its presentation's render tree:
//! its pointer input, and the hover refresh after a frame when it probes, hit-test that
//! subtree from its root, in the root's local coordinates (ADR-0207 §5).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_interaction::events::{PointerEvent, PointerKind, make_down_event, make_up_event};
use flui_interaction::ids::{EmbeddedSurfaceId, InputSurface};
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
    subtree_cancels: Cell<usize>,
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
        let cancelled = Rc::clone(&self.log);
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
                            .on_pointer_cancel(move |_, _| {
                                cancelled
                                    .subtree_cancels
                                    .set(cancelled.subtree_cancels.get() + 1);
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
    scene_runtime_holding(false)
}

/// [`scene_runtime`], its first frame withheld when `hold` is set, so the
/// tree is laid out but not committed and pointer input is held.
fn scene_runtime_holding(hold: bool) -> (UiRuntime, PresentationId, Signal<u32>, Rc<SceneLog>) {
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
    if hold {
        ui_runtime.defer_first_frame();
    }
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
        Offset::new(INSET + 100.0, INSET + 100.0),
    );
    assert_eq!(
        downs(&log),
        (2, 1),
        "past the inset listener, only the window's root has a listener: the rebound surface walks it"
    );

    ui_runtime
        .release_surface(id, embedded)
        .expect("the surface is bound");
    tap(&ui_runtime, id, surface, at);
    assert_eq!(downs(&log), (2, 1), "a released surface hits nothing");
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
    assert_eq!(downs(&log), (2, 1), "a surface with no root hits nothing");
}

/// A still mouse over a region on an embedded surface exits it once a frame
/// moves the region from under it, with no motion in between, after a frame
/// that moved nothing.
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
    // A frame that moves nothing leaves the hover, and records the revision the next frame's
    // shift moves past (issue #3589).
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut ScriptedSink::always_presents()));
    assert_eq!(*log.hover.borrow(), ["enter"], "an idle frame keeps it");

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

/// A buttonless mouse move at `at` on `surface` of `id`'s window, its moves
/// flushed as a frame would.
fn hover_on(ui_runtime: &UiRuntime, id: PresentationId, surface: InputSurface, at: Offset) {
    let mut hover = flui_interaction::events::make_move_event_for_id(
        flui_interaction::ids::PointerId::try_from(3_u64).expect("nonzero"),
        at,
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
}

fn frame(ui_runtime: &UiRuntime) {
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut ScriptedSink::always_presents()));
}

/// A surface binds only a box node of its presentation's live tree, checked
/// when it is embedded and when it is rebound; a refusal changes nothing.
pub(crate) fn a_surface_binds_only_a_live_box_of_its_presentations_tree() {
    let (ui_runtime, id, _shift, log) = scene_runtime();
    let (_, subtree_root) = listener_roots(&ui_runtime, id);
    let gone = RenderId::new(1_000_000);
    assert_eq!(
        ui_runtime.embed_surface(id, gone),
        Err(EmbedSurfaceError::UnknownRoot(gone))
    );
    let surface = ui_runtime
        .embed_surface(id, subtree_root)
        .expect("the inset listener is a box of the tree");
    let InputSurface::Embedded(embedded) = surface else {
        panic!("embed_surface mints an embedded surface");
    };
    assert_eq!(
        ui_runtime.rebind_surface(id, embedded, gone),
        Err(EmbedSurfaceError::UnknownRoot(gone))
    );
    let busy = ui_runtime
        .presentations
        .get(id)
        .expect("installed")
        .renderer()
        .root_pipeline_owner()
        .with_mut(|_| ui_runtime.rebind_surface(id, embedded, subtree_root));
    assert_eq!(busy, Err(EmbedSurfaceError::RenderTreeBusy));
    tap(&ui_runtime, id, surface, Offset::new(10.0, 10.0));
    assert_eq!(
        downs(&log),
        (0, 1),
        "the refused rebinds left the surface on its subtree"
    );

    // A sliver under a scroll view.
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&flui_widgets::CustomScrollView::new((
            flui_widgets::SliverToBoxAdapter::new().child(SizedBox::new(10.0, 10.0)),
        )))
        .expect("root attaches");
    frame(&ui_runtime);
    let sliver = ui_runtime
        .widgets()
        .pipeline_owner()
        .and_then(|owner| {
            owner.with(|owner| {
                owner
                    .render_tree()
                    .iter()
                    .find_map(|(id, node)| node.as_sliver().is_some().then_some(id))
            })
        })
        .expect("the scroll view holds a sliver");
    assert_eq!(
        ui_runtime.embed_surface(ui_runtime.presentation_id(), sliver),
        Err(EmbedSurfaceError::SliverRoot(sliver))
    );
}

/// Rebinding or releasing a surface ends what it had open: the region a still
/// mouse hovered exits, and no frame enters it again; a contact hears its
/// Cancel; held input never replays; and a released surface's input is
/// refused.
pub(crate) fn rebinding_or_releasing_a_surface_ends_what_it_had_open() {
    for release in [false, true] {
        let (ui_runtime, id, _shift, log) = scene_runtime();
        let (_, subtree_root) = listener_roots(&ui_runtime, id);
        let surface = ui_runtime
            .embed_surface(id, subtree_root)
            .expect("the presentation mints a surface");
        let InputSurface::Embedded(embedded) = surface else {
            panic!("embed_surface mints an embedded surface");
        };
        hover_on(&ui_runtime, id, surface, Offset::new(10.0, 10.0));
        assert_eq!(*log.hover.borrow(), ["enter"]);
        // Rebound to the same root, the region is still under the mouse's
        // last position: only the end of the surface's hover exits it.
        if release {
            ui_runtime.release_surface(id, embedded)
        } else {
            ui_runtime.rebind_surface(id, embedded, subtree_root)
        }
        .expect("the surface is bound");
        assert_eq!(
            *log.hover.borrow(),
            ["enter", "exit"],
            "release {release}: the surface's hover exits before any frame"
        );
        frame(&ui_runtime);
        assert_eq!(
            *log.hover.borrow(),
            ["enter", "exit"],
            "release {release}: the frame's refresh enters nothing"
        );
        if release {
            hover_on(&ui_runtime, id, surface, Offset::new(10.0, 10.0));
            tap(&ui_runtime, id, surface, Offset::new(10.0, 10.0));
            frame(&ui_runtime);
            assert_eq!(*log.hover.borrow(), ["enter", "exit"]);
            assert_eq!(downs(&log), (0, 0), "a released surface's input is refused");
        }

        // A contact open on the surface.
        let (ui_runtime, id, _shift, log) = scene_runtime();
        let (window_root, subtree_root) = listener_roots(&ui_runtime, id);
        let surface = ui_runtime
            .embed_surface(id, subtree_root)
            .expect("the presentation mints a surface");
        let InputSurface::Embedded(embedded) = surface else {
            panic!("embed_surface mints an embedded surface");
        };
        let at = Offset::new(10.0, 10.0);
        ui_runtime.enter(|ui_runtime| {
            ui_runtime.handle_input_on(
                id,
                surface,
                PlatformInput::Pointer(
                    make_down_event(at, PointerKind::Touch).expect("finite test position"),
                ),
            );
        });
        if release {
            ui_runtime.release_surface(id, embedded)
        } else {
            ui_runtime.rebind_surface(id, embedded, window_root)
        }
        .expect("the surface is bound");
        assert_eq!(
            log.subtree_cancels.get(),
            1,
            "release {release}: the contact hears its Cancel"
        );
        let presentation = ui_runtime.presentations.get(id).expect("installed");
        assert_eq!(presentation.gestures().active_pointer_count(), 0);

        // A Down held before the first commit.
        let (ui_runtime, id, _shift, log) = scene_runtime_holding(true);
        let (window_root, subtree_root) = listener_roots(&ui_runtime, id);
        let surface = ui_runtime
            .embed_surface(id, subtree_root)
            .expect("the presentation mints a surface");
        let InputSurface::Embedded(embedded) = surface else {
            panic!("embed_surface mints an embedded surface");
        };
        tap(&ui_runtime, id, surface, at);
        let presentation = ui_runtime.presentations.get(id).expect("installed");
        assert!(!presentation.held_pointer_input().borrow().is_empty());
        if release {
            ui_runtime.release_surface(id, embedded)
        } else {
            ui_runtime.rebind_surface(id, embedded, window_root)
        }
        .expect("the surface is bound");
        if release {
            tap(&ui_runtime, id, surface, at);
            assert!(
                presentation.held_pointer_input().borrow().is_empty(),
                "a released surface's input is refused, not held"
            );
        }
        ui_runtime.allow_first_frame();
        frame(&ui_runtime);
        assert_eq!(
            downs(&log),
            (0, 0),
            "release {release}: the held tap never replays, to either root"
        );
    }
}

/// Every surface call names a presentation this runtime hosts, and a surface
/// is released once.
pub(crate) fn a_surface_call_names_a_hosted_presentation_and_a_bound_surface() {
    let (ui_runtime, id, _shift, _log) = scene_runtime();
    let (_, subtree_root) = listener_roots(&ui_runtime, id);
    let surface = ui_runtime
        .embed_surface(id, subtree_root)
        .expect("the presentation mints a surface");
    let InputSurface::Embedded(embedded) = surface else {
        panic!("embed_surface mints an embedded surface");
    };
    let stranger = PresentationId::new(9_999);
    assert_ne!(stranger, id);
    let unknown = Err(EmbedSurfaceError::UnknownPresentation(stranger));
    assert_eq!(ui_runtime.embed_surface(stranger, subtree_root), unknown);
    assert_eq!(
        ui_runtime.rebind_surface(stranger, embedded, subtree_root),
        unknown.map(|_| ())
    );
    assert_eq!(
        ui_runtime.release_surface(stranger, embedded),
        unknown.map(|_| ())
    );

    assert_eq!(ui_runtime.release_surface(id, embedded), Ok(()));
    assert_eq!(
        ui_runtime.release_surface(id, embedded),
        Err(EmbedSurfaceError::UnboundSurface(embedded)),
        "a released surface is not released again"
    );
}

/// A root scene whose listener's cancel handler fails, so a contact on a
/// surface shown at its root fails when it is cancelled.
fn failing_cancel_runtime() -> (UiRuntime, PresentationId, InputSurface, EmbeddedSurfaceId) {
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    ui_runtime
        .attach_root_widget(
            &Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .on_pointer_cancel(|_, _| {
                    fail_cancel();
                })
                .child(SizedBox::new(40.0, 40.0)),
        )
        .expect("root attaches");
    ui_runtime.synchronize_window_snapshot(
        id,
        flui_platform::WindowExecutionState::Running,
        true,
        true,
    );
    frame(&ui_runtime);
    let root = ui_runtime
        .widgets()
        .pipeline_owner()
        .and_then(|owner| owner.with(flui_rendering::pipeline::PipelineOwner::root_id))
        .expect("a mounted tree");
    let surface = ui_runtime
        .embed_surface(id, root)
        .expect("the presentation mints a surface");
    let InputSurface::Embedded(embedded) = surface else {
        panic!("embed_surface mints an embedded surface");
    };
    (ui_runtime, id, surface, embedded)
}

/// Ending a surface's input asks for a frame, also when a handler that the
/// end ran panicked, and then raises that panic.
pub(crate) fn ending_a_surfaces_input_asks_for_a_frame_and_raises_a_handler_panic() {
    for release in [false, true] {
        let (ui_runtime, id, surface, embedded) = failing_cancel_runtime();
        let root = ui_runtime
            .widgets()
            .pipeline_owner()
            .and_then(|owner| owner.with(flui_rendering::pipeline::PipelineOwner::root_id))
            .expect("a mounted tree");
        let end = |ui_runtime: &UiRuntime| {
            if release {
                ui_runtime.release_surface(id, embedded)
            } else {
                ui_runtime.rebind_surface(id, embedded, root)
            }
        };

        // Nothing open: the end is quiet and asks for a frame.
        assert!(!ui_runtime.needs_redraw(), "release {release}: a frame ran");
        end(&ui_runtime).expect("the surface is bound");
        assert!(
            ui_runtime.needs_redraw(),
            "release {release}: ending the surface's input asks for a frame"
        );

        // A contact open: its cancel handler fails.
        let (ui_runtime, id, surface, embedded) = if release {
            failing_cancel_runtime()
        } else {
            (ui_runtime, id, surface, embedded)
        };
        frame(&ui_runtime);
        assert!(!ui_runtime.needs_redraw());
        let down = make_down_event(Offset::new(5.0, 5.0), PointerKind::Touch)
            .expect("finite test position");
        ui_runtime.enter(|ui_runtime| {
            ui_runtime.handle_input_on(id, surface, PlatformInput::Pointer(down));
        });
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if release {
                ui_runtime.release_surface(id, embedded)
            } else {
                ui_runtime.rebind_surface(id, embedded, root)
            }
        }));
        let payload = failure.expect_err("the cancel handler's failure is raised");
        assert_eq!(
            flui_foundation::panic::payload_text(&*payload),
            Some("cancel handler failed"),
            "release {release}"
        );
        assert!(
            ui_runtime.needs_redraw(),
            "release {release}: the frame is asked for before the failure is raised"
        );
        let presentation = ui_runtime.presentations.get(id).expect("installed");
        assert_eq!(presentation.gestures().active_pointer_count(), 0);
        assert_eq!(
            presentation.shows_surface(InputSurface::Embedded(embedded)),
            !release
        );
    }
}

/// Pointer input on a released surface is refused before anything holds or
/// routes it, hover included; the window's own input is refused when the
/// presentation's lifecycle refuses it.
pub(crate) fn input_that_names_nothing_is_refused_before_it_is_held_or_routed() {
    let (ui_runtime, id, _shift, log) = scene_runtime_holding(true);
    let (_, subtree_root) = listener_roots(&ui_runtime, id);
    let surface = ui_runtime
        .embed_surface(id, subtree_root)
        .expect("the presentation mints a surface");
    let InputSurface::Embedded(embedded) = surface else {
        panic!("embed_surface mints an embedded surface");
    };
    ui_runtime
        .release_surface(id, embedded)
        .expect("the surface is bound");
    hover_on(&ui_runtime, id, surface, Offset::new(10.0, 10.0));
    let presentation = ui_runtime.presentations.get(id).expect("installed");
    assert!(
        presentation.held_pointer_input().borrow().is_empty(),
        "a released surface's hover is refused, not held"
    );

    // The window's input waits for the commit, until the lifecycle refuses it.
    hover_on(
        &ui_runtime,
        id,
        InputSurface::Window,
        Offset::new(10.0, 10.0),
    );
    assert!(!presentation.held_pointer_input().borrow().is_empty());
    presentation.held_pointer_input().borrow_mut().clear();
    presentation.suspend();
    tap(
        &ui_runtime,
        id,
        InputSurface::Window,
        Offset::new(10.0, 10.0),
    );
    hover_on(
        &ui_runtime,
        id,
        InputSurface::Window,
        Offset::new(10.0, 10.0),
    );
    assert!(
        presentation.held_pointer_input().borrow().is_empty(),
        "a suspended window's pointer input is refused"
    );
    assert_eq!(presentation.gestures().active_pointer_count(), 0);
    assert_eq!(downs(&log), (0, 0));
}

fn fail_cancel() {
    panic!("cancel handler failed");
}

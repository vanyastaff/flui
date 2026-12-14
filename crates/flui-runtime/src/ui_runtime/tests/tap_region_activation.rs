//! The door of an accessibility action, `PresentationState::dispatch_semantics_action`, tells
//! the window's tap regions of an activation before it invokes the handler, and runs no
//! handler for a presentation a region's callback closed (ADR-0424 §6). The agent reaches the
//! door as a host does; the regions' classification is pinned in `flui-widgets`' `tap_region`
//! tests.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::RenderId;
use flui_interaction::ids::InputSurface;
use flui_interaction::pointer::{TapRegionEvent, TapSide};
use flui_protocol::method;
use flui_protocol::{error::ErrorCode, wire::ActionName};
use flui_view::dev_agent::AgentWindow;
use flui_widgets::{Positioned, Semantics, Stack, TapRegion};

use super::agent_semantics::{act_params, answer, find, frame, read};
use super::*;

/// What the scene's regions heard, one line per event: the region's name, the phase and the
/// side.
type Log = Rc<RefCell<Vec<String>>>;

/// A region named `around` holding a node named `Target` that counts its clicks, and beside it
/// a region named `beside`. On its outside tap, `beside` stops the runtime's presentations
/// when `closes` is set.
#[derive(Clone)]
struct Scene {
    log: Log,
    clicks: Rc<Cell<u32>>,
    runtime: Rc<RefCell<Weak<UiRuntime>>>,
    closes: bool,
}

impl flui_view::View for Scene {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// `child` in a region named `name` that writes every event it hears to `log`.
fn logged(name: &'static str, log: &Log, child: impl IntoView) -> TapRegion {
    let log = Rc::clone(log);
    TapRegion::new(child).on_event(move |_ctx, event: &TapRegionEvent, side: TapSide| {
        log.borrow_mut()
            .push(format!("{name} {:?} {side:?}", event.phase));
    })
}

impl StatelessView for Scene {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let clicks = Rc::clone(&self.clicks);
        let target = Semantics::new()
            .container(true)
            .label("Target")
            .on_click(move |_ctx| clicks.set(clicks.get() + 1))
            .child(SizedBox::new(100.0, 100.0));
        let runtime = Rc::clone(&self.runtime);
        let closes = self.closes;
        let beside = logged("beside", &self.log, SizedBox::new(100.0, 100.0)).on_tap_outside(
            move |_ctx, _event| {
                if closes && let Some(runtime) = runtime.borrow().upgrade() {
                    runtime.stop_presentations();
                }
            },
        );
        Stack::new((
            Positioned::new(logged("around", &self.log, target))
                .left(0.0)
                .top(0.0),
            Positioned::new(beside).left(200.0).top(0.0),
        ))
    }
}

/// A runtime showing a [`Scene`], its agent window and its first frame.
fn shown(closes: bool) -> (Rc<UiRuntime>, Scene, AgentWindow) {
    let ui_runtime = Rc::new(UiRuntime::for_test());
    let scene = Scene {
        log: Log::default(),
        clicks: Rc::new(Cell::new(0)),
        runtime: Rc::new(RefCell::new(Rc::downgrade(&ui_runtime))),
        closes,
    };
    ui_runtime
        .enter(|ui_runtime| {
            ui_runtime.attach_root_widget_to_for_test(ui_runtime.presentation_id(), &scene)
        })
        .expect("the scene attaches");
    let window = ui_runtime
        .dev_agent_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    (ui_runtime, scene, window)
}

/// Clicks the node named `Target` through the agent and answers the agent's error code.
fn click_target(ui_runtime: &UiRuntime, window: &AgentWindow) -> Result<(), ErrorCode> {
    let target = find(&read(ui_runtime, window), "Target").id;
    let reply = window
        .call::<method::ElementPerformAction>(act_params(window, target, ActionName::Invoke))
        .expect("the inbox has room");
    answer(ui_runtime, reply)
        .map(|_outcome| ())
        .map_err(|error| error.code)
}

/// A region's callback that closes the presentation while it hears an activation leaves the
/// handler unrun: the door checks for a close again after the regions were told, and the
/// agent hears that the window is gone.
///
/// Fails if the door invokes the handler without the second closing check.
#[test]
fn a_presentation_closed_by_a_region_callback_runs_no_handler() {
    let (ui_runtime, scene, window) = shown(true);

    let answered = click_target(&ui_runtime, &window);

    assert_eq!(scene.clicks.get(), 0, "the handler did not run");
    assert!(answered.is_err(), "the agent heard a refusal: {answered:?}");
    let lines = scene.log.borrow().clone();
    assert!(
        lines.contains(&"beside Tap Outside".to_owned()),
        "the region heard the activation that closed the window: {lines:?}"
    );
}

/// The same scene, its region closing nothing: the handler runs after the regions heard the
/// activation.
#[test]
fn a_region_callback_that_closes_nothing_lets_the_handler_run() {
    let (ui_runtime, scene, window) = shown(false);

    let answered = click_target(&ui_runtime, &window);

    assert_eq!(answered, Ok(()));
    assert_eq!(scene.clicks.get(), 1, "the handler ran");
    assert_eq!(
        *scene.log.borrow(),
        [
            "beside Down Outside",
            "around Down Inside",
            "beside Up Outside",
            "around Up Inside",
            "beside Tap Outside",
            "around Tap Inside",
        ]
    );
}

/// An activation of a node inside the subtree an embedded surface shows is inside the region
/// around that subtree: the door walks the render ancestry of the node, which passes the
/// surface's root, as a pointer's down reads the marks around it.
///
/// Fails if the door reads only the ancestry inside the embedded subtree.
#[test]
fn a_press_on_an_embedded_view_is_inside_the_region_around_it() {
    let (ui_runtime, scene, window) = shown(false);
    let id = ui_runtime.presentation_id();
    // The embedded subtree is the node's own render object, below the region `around`.
    let target = ui_runtime
        .presentations
        .get(id)
        .expect("installed")
        .pipeline()
        .with(|owner| {
            let semantics = owner
                .semantics_owner()
                .expect("the agent turned semantics on");
            let root = semantics.root().expect("a committed tree");
            fn labelled(
                semantics: &flui_semantics::SemanticsOwner,
                id: flui_foundation::SemanticsId,
            ) -> Option<RenderId> {
                let node = semantics.get(id)?;
                if node.config().label() == Some("Target") {
                    return node.source_render_id();
                }
                node.children()
                    .iter()
                    .find_map(|child| labelled(semantics, *child))
            }
            labelled(semantics, root)
        })
        .expect("the target's node has a render object");
    let surface = ui_runtime
        .embed_surface(id, target)
        .expect("the target is a live box");
    assert!(matches!(surface, InputSurface::Embedded(_)));

    let answered = click_target(&ui_runtime, &window);

    assert_eq!(answered, Ok(()));
    assert_eq!(scene.clicks.get(), 1);
    let lines = scene.log.borrow().clone();
    for line in [
        "around Down Inside",
        "around Up Inside",
        "around Tap Inside",
    ] {
        assert!(lines.contains(&line.to_owned()), "{line} in {lines:?}");
    }
}

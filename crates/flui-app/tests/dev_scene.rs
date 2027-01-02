//! The scene hook an application installs with `AppConfig::dev_scene`
//! (ADR-0311 §3): who builds it, when, and what is left when it fails. Each
//! row runs a whole application on the headless platform, where the window
//! renders with the kit's stand-in renderer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_app::testing::{HeadlessRun, HeadlessRunHandle, RunExit};
use flui_app::{AppConfig, Application};
use flui_layer::Scene;
use flui_view::dev_reload::DevSceneHook;
use flui_view::{NewWindow, OpenWindow};
use flui_widgets::SizedBox;

/// What the hooks of one configuration did.
#[derive(Default)]
struct HookCounts {
    /// The calls of the factory.
    built: Cell<usize>,
    /// The frames a hook was asked for.
    asked: Cell<usize>,
    destroyed: Cell<usize>,
}

fn count(cell: &Cell<usize>) {
    cell.set(cell.get() + 1);
}

/// Where a hook panics, as user code may.
#[derive(Clone, Copy, PartialEq)]
enum Panics {
    Never,
    InItsFactory,
    InItsFrameAndItsDrop,
    InItsDrop,
}

/// A hook that draws an empty scene and stays on the thread that built it.
struct Drawing {
    scene: Rc<Scene>,
    hook_counts: Rc<HookCounts>,
    panics: Panics,
}

impl DevSceneHook for Drawing {
    #[expect(unsafe_code, reason = "implements `scene_frame`, an `unsafe fn`")]
    unsafe fn scene_frame(
        &mut self,
        _width: f64,
        _height: f64,
        render: &mut dyn FnMut(&Scene, bool) -> bool,
    ) -> bool {
        count(&self.hook_counts.asked);
        assert!(
            self.panics != Panics::InItsFrameAndItsDrop,
            "the hook's frame panics"
        );
        render(&self.scene, false)
    }
}

impl Drop for Drawing {
    fn drop(&mut self) {
        count(&self.hook_counts.destroyed);
        assert!(self.panics == Panics::Never, "the hook's drop panics");
    }
}

fn drawing(hook_counts: &Rc<HookCounts>, panics: Panics) -> AppConfig {
    let hook_counts = Rc::clone(hook_counts);
    AppConfig::new().dev_scene(move || {
        count(&hook_counts.built);
        assert!(panics != Panics::InItsFactory, "the factory panics");
        Drawing {
            scene: Rc::new(Scene::default()),
            hook_counts: Rc::clone(&hook_counts),
            panics,
        }
    })
}

/// An application with `config`, its main window open and its first frame shown.
fn running(config: AppConfig) -> HeadlessRunHandle {
    let run = HeadlessRun::start(Application::new().config(config), SizedBox::square(10.0));
    for _ in 0..4 {
        run.run_owner_turn();
    }
    run
}

fn frames_presented(run: &HeadlessRunHandle) -> u64 {
    let window = run
        .open_windows()
        .into_iter()
        .next()
        .expect("the main window");
    run.renderer(&window)
        .expect("the window renders")
        .frames_presented()
}

fn quit(run: HeadlessRunHandle) {
    for window in run.open_windows() {
        assert!(window.simulate_close(), "nothing holds the window");
    }
    run.run_owner_turn();
    let report = run.join().expect("the run ends");
    assert_eq!(report.exit, RunExit::Returned);
}

/// Two loops started from clones of one configuration each build a hook of
/// their own, once, and destroy it as they end.
#[test]
fn each_loop_builds_a_hook_of_its_own_and_destroys_it() {
    let hook_counts = Rc::new(HookCounts::default());
    let config = drawing(&hook_counts, Panics::Never);
    assert_eq!(
        hook_counts.built.get(),
        0,
        "installing a factory builds nothing"
    );
    for loops in 1..=2 {
        let asked = hook_counts.asked.get();
        let run = running(config.clone());
        assert_eq!(hook_counts.built.get(), loops, "one hook for the loop");
        assert!(
            hook_counts.asked.get() > asked,
            "the window's frame asks the hook"
        );
        assert!(frames_presented(&run) > 0, "the scene is shown");
        assert_eq!(
            hook_counts.destroyed.get(),
            loops - 1,
            "kept while the loop runs"
        );
        quit(run);
        assert_eq!(
            hook_counts.destroyed.get(),
            loops,
            "destroyed as the loop ends"
        );
    }
}

/// A factory that panics leaves the loop without the hook: the window draws
/// its widgets, and the loop does not call the factory again.
#[test]
fn a_factory_that_panics_leaves_the_window_its_widgets() {
    let hook_counts = Rc::new(HookCounts::default());
    let run = running(drawing(&hook_counts, Panics::InItsFactory));
    assert!(frames_presented(&run) > 0, "the widget frame is shown");
    assert_eq!((hook_counts.built.get(), hook_counts.asked.get()), (1, 0));
    quit(run);
}

/// A hook that panics, in its frame and again as it is dropped for it, is
/// asked once: the frame shows the widgets and the run ends as any other.
#[test]
fn a_hook_that_panics_is_dropped_and_the_frame_shows_the_widgets() {
    let hook_counts = Rc::new(HookCounts::default());
    let run = running(drawing(&hook_counts, Panics::InItsFrameAndItsDrop));
    assert!(frames_presented(&run) > 0, "the widget frame is shown");
    assert_eq!(
        (
            hook_counts.built.get(),
            hook_counts.asked.get(),
            hook_counts.destroyed.get()
        ),
        (1, 1, 1)
    );
    quit(run);
}

/// A hook whose drop panics as the loop ends is destroyed contained: the run
/// returns as any other.
#[test]
fn a_hook_that_panics_as_the_loop_ends_ends_with_it() {
    let hook_counts = Rc::new(HookCounts::default());
    let run = running(drawing(&hook_counts, Panics::InItsDrop));
    assert_eq!(hook_counts.destroyed.get(), 0, "kept while the loop runs");
    quit(run);
    assert_eq!(
        (hook_counts.built.get(), hook_counts.destroyed.get()),
        (1, 1)
    );
}

/// A window opened beside the main one asks the loop's hook for its frame, and
/// opening it builds no hook of its own.
#[test]
fn a_second_window_asks_the_loops_hook() {
    let hook_counts = Rc::new(HookCounts::default());
    let opened: Rc<RefCell<Option<OpenWindow>>> = Rc::default();
    let kept = Rc::clone(&opened);
    let run = HeadlessRun::start(
        Application::new()
            .config(drawing(&hook_counts, Panics::Never))
            .on_ready(move |_, windows| {
                let window = windows
                    .expect("the desktop runner hands on_ready the capability")
                    .open(NewWindow::new(), SizedBox::square(10.0))
                    .expect("the runner admits the open");
                kept.replace(Some(window));
            }),
        SizedBox::square(10.0),
    );
    for _ in 0..8 {
        run.run_owner_turn();
    }
    let windows = run.open_windows();
    assert_eq!(windows.len(), 2, "the main window and the opened one");
    for window in &windows {
        let renderer = run.renderer(window).expect("the window renders");
        assert!(renderer.frames_presented() > 0, "the window shows a frame");
    }
    assert_eq!(hook_counts.built.get(), 1, "one hook for the loop");
    assert!(hook_counts.asked.get() >= 2, "each window's frame asks it");
    quit(run);
    assert_eq!(hook_counts.destroyed.get(), 1);
}

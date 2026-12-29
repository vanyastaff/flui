//! The scene hook an application installs with `AppConfig::dev_scene`
//! (ADR-0311 §3): who builds it, when, and what is left when it fails. Each
//! row runs a whole application on the headless platform, where the window
//! renders with the kit's stand-in renderer.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::ThreadId;

use flui_app::testing::{HeadlessRun, HeadlessRunHandle, RunExit};
use flui_app::{AppConfig, Application};
use flui_foundation::sync::CrossThreadMutex;
use flui_layer::Scene;
use flui_view::dev_reload::DevSceneHook;
use flui_widgets::SizedBox;

/// What the hooks of one configuration did.
#[derive(Default)]
struct Seen {
    /// The thread of each call of the factory.
    built: CrossThreadMutex<Vec<ThreadId>>,
    /// The frames a hook was asked for.
    asked: AtomicUsize,
    destroyed: AtomicUsize,
}

impl Seen {
    fn built(&self) -> usize {
        self.built.lock().len()
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn destroyed(&self) -> usize {
        self.destroyed.load(Ordering::SeqCst)
    }
}

/// Where a hook panics, as user code may.
#[derive(Clone, Copy, PartialEq)]
enum Panics {
    Never,
    InItsFactory,
    InItsFrameAndItsDrop,
}

/// A hook that draws an empty scene and stays on the thread that built it.
struct Drawing {
    scene: Rc<Scene>,
    seen: Arc<Seen>,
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
        self.seen.asked.fetch_add(1, Ordering::SeqCst);
        assert!(self.panics == Panics::Never, "the hook's frame panics");
        render(&self.scene, false)
    }
}

impl Drop for Drawing {
    fn drop(&mut self) {
        self.seen.destroyed.fetch_add(1, Ordering::SeqCst);
        assert!(self.panics == Panics::Never, "the hook's drop panics");
    }
}

fn drawing(seen: &Arc<Seen>, panics: Panics) -> AppConfig {
    let seen = Arc::clone(seen);
    AppConfig::new().dev_scene(move || {
        seen.built.lock().push(std::thread::current().id());
        assert!(panics != Panics::InItsFactory, "the factory panics");
        Drawing {
            scene: Rc::new(Scene::default()),
            seen: Arc::clone(&seen),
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
/// their own, once, on their own thread, and destroy it as they end.
pub(crate) fn each_loop_builds_a_hook_of_its_own_and_destroys_it() {
    let seen = Arc::new(Seen::default());
    let config = drawing(&seen, Panics::Never);
    assert_eq!(seen.built(), 0, "installing a factory builds nothing");
    let mut threads = Vec::new();
    for loops in 1..=2 {
        let config = config.clone();
        let started = Arc::clone(&seen);
        let thread = std::thread::spawn(move || {
            let asked = started.asked();
            let run = running(config);
            assert_eq!(started.built(), loops, "one hook for the loop");
            assert!(started.asked() > asked, "the window's frame asks the hook");
            assert!(frames_presented(&run) > 0, "the scene is shown");
            assert_eq!(started.destroyed(), loops - 1, "kept while the loop runs");
            quit(run);
            assert_eq!(started.destroyed(), loops, "destroyed as the loop ends");
            std::thread::current().id()
        });
        threads.push(thread.join().expect("the loop's thread"));
    }
    assert_eq!(*seen.built.lock(), threads, "each on its loop's thread");
}

/// A factory that panics leaves the loop without the hook: the window draws
/// its widgets, and the loop does not call the factory again.
pub(crate) fn a_factory_that_panics_leaves_the_window_its_widgets() {
    let seen = Arc::new(Seen::default());
    let run = running(drawing(&seen, Panics::InItsFactory));
    assert!(frames_presented(&run) > 0, "the widget frame is shown");
    assert_eq!((seen.built(), seen.asked()), (1, 0));
    quit(run);
}

/// A hook that panics, in its frame and again as it is dropped for it, is
/// asked once: the frame shows the widgets and the run ends as any other.
pub(crate) fn a_hook_that_panics_is_dropped_and_the_frame_shows_the_widgets() {
    let seen = Arc::new(Seen::default());
    let run = running(drawing(&seen, Panics::InItsFrameAndItsDrop));
    assert!(frames_presented(&run) > 0, "the widget frame is shown");
    assert_eq!((seen.built(), seen.asked(), seen.destroyed()), (1, 1, 1));
    quit(run);
}

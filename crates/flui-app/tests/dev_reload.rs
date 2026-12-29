//! The reload hook an application installs with `AppConfig::dev_reload` (ADR-0311 §2): each event
//! loop builds its own as it starts, polls it for every window, and detaches and destroys it as
//! it ends.

use std::cell::Cell;
use std::rc::Rc;

use flui_app::testing::{HeadlessRun, HeadlessRunHandle, ScriptedOutcome, ScriptedReload};
use flui_app::{AppConfig, Application, ExitPolicy};
use flui_view::NewWindow;
use flui_view::dev_reload::{
    CodeVersion, DevReloadHook, LayoutEpoch, ReloadEvent, ReloadOutcome, ReloadWake, Revision,
};
use flui_widgets::SizedBox;

fn version(layout: u64, revision: u64) -> CodeVersion {
    CodeVersion::new(
        LayoutEpoch::try_new(layout).expect("a test layout is not zero"),
        Revision::try_new(revision).expect("a test revision is not zero"),
    )
}

/// How many hooks a factory built, and how many of them are destroyed.
#[derive(Default)]
struct Lives {
    built: Cell<usize>,
    destroyed: Cell<usize>,
}

impl Lives {
    fn get(&self) -> (usize, usize) {
        (self.built.get(), self.destroyed.get())
    }
}

/// The scripted hook, counted as it is destroyed.
struct Counted {
    hook: ScriptedReload,
    lives: Rc<Lives>,
}

impl DevReloadHook for Counted {
    fn attach(&mut self, wake: ReloadWake) {
        self.hook.attach(wake);
    }

    fn detach(&mut self) {
        self.hook.detach();
    }

    fn poll(&mut self) -> ReloadEvent {
        self.hook.poll()
    }

    fn run_entry(&mut self) {
        self.hook.run_entry();
    }

    fn applied(&mut self, outcome: &ReloadOutcome<'_>) {
        self.hook.applied(outcome);
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.lives.destroyed.set(self.lives.destroyed.get() + 1);
    }
}

/// A configuration whose loops each build a [`Counted`] handle on `hook`.
fn installing(hook: &ScriptedReload, lives: &Rc<Lives>) -> AppConfig {
    let (hook, lives) = (hook.clone(), Rc::clone(lives));
    AppConfig::new()
        .exit_policy(ExitPolicy::ExplicitQuit)
        .dev_reload(move || {
            lives.built.set(lives.built.get() + 1);
            Counted {
                hook: hook.clone(),
                lives: Rc::clone(&lives),
            }
        })
}

fn turns(run: &HeadlessRunHandle) {
    for _ in 0..8 {
        run.run_owner_turn();
    }
}

/// Two loops started from clones of one configuration each build, attach, detach and destroy a
/// hook of their own; a window opened beside the main one is reloaded by the loop's.
pub(crate) fn each_loop_builds_a_hook_of_its_own_for_every_window() {
    let (hook, lives) = (ScriptedReload::new(), Rc::new(Lives::default()));
    let config = installing(&hook, &lives);
    assert_eq!(lives.get(), (0, 0), "installing the factory builds nothing");
    for ran in 0..2 {
        let run = HeadlessRun::start(
            Application::new()
                .config(config.clone())
                .on_ready(|_, windows| {
                    windows
                        .expect("the desktop runner hands on_ready the capability")
                        .open(NewWindow::new(), SizedBox::square(10.0))
                        .expect("the runner admits the open")
                        .detach();
                }),
            SizedBox::square(10.0),
        );
        turns(&run);
        assert_eq!(run.open_windows().len(), 2, "both windows are open");
        assert_eq!(lives.get(), (ran + 1, ran), "one hook for the loop");
        assert!(hook.is_attached());
        hook.load(version(1, 1));
        turns(&run);
        assert_eq!(
            hook.take_outcomes(),
            [ScriptedOutcome::Reassembled(version(1, 1))],
            "both windows reassembled to the version the one hook reported"
        );
        run.join().expect("the run ends");
        assert!(!hook.is_attached(), "the loop's end detaches the hook");
        assert_eq!(lives.get(), (ran + 1, ran + 1), "and destroys it");
    }
}

/// A factory that panics leaves its loop without reload, and the next loop calls it again.
pub(crate) fn a_factory_that_panics_leaves_its_loop_without_reload() {
    let (hook, calls) = (ScriptedReload::new(), Rc::new(Cell::new(0)));
    let config = AppConfig::new()
        .exit_policy(ExitPolicy::ExplicitQuit)
        .dev_reload({
            let (hook, calls) = (hook.clone(), Rc::clone(&calls));
            move || {
                calls.set(calls.get() + 1);
                assert!(calls.get() > 1, "the first call panics");
                hook.clone()
            }
        });
    for attached in [false, true] {
        let run = HeadlessRun::start(
            Application::new().config(config.clone()),
            SizedBox::square(10.0),
        );
        turns(&run);
        assert_eq!(run.open_windows().len(), 1, "the window opens either way");
        assert_eq!(hook.is_attached(), attached);
        run.join().expect("the run ends");
    }
    assert_eq!(calls.get(), 2, "each loop calls the factory once");
}

/// A development restart keeps the hook the loop started with: the later application's factory is
/// never called.
pub(crate) fn a_restart_never_calls_the_later_applications_factory() {
    let (hook, lives) = (ScriptedReload::new(), Rc::new(Lives::default()));
    let later = Rc::new(Lives::default());
    hook.entry({
        let later = Rc::clone(&later);
        move || {
            Application::new()
                .config(installing(&ScriptedReload::new(), &later))
                .run(SizedBox::square(20.0))
                .expect("the run hands its application over");
        }
    });
    let run = HeadlessRun::start(
        Application::new().config(installing(&hook, &lives)),
        SizedBox::square(10.0),
    );
    hook.load(version(1, 1));
    turns(&run);
    hook.load(version(2, 2));
    turns(&run);
    assert!(
        matches!(
            hook.take_outcomes().last(),
            Some(ScriptedOutcome::Restarted(restarted, _)) if *restarted == version(2, 2)
        ),
        "the application restarted"
    );
    assert_eq!((lives.get(), later.get()), ((1, 0), (0, 0)));
    run.join().expect("the run ends");
    assert_eq!((lives.get(), later.get()), ((1, 1), (0, 0)));
}

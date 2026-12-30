//! An application that hid its windows and left nothing to reach it by shows one
//! again (ADR-0534 §9).
//!
//! An application closes to its status icon by hiding its window. The desktop may
//! then take the icon away: its panel ends, or the extension that showed it is turned
//! off. The user could only end the process.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use flui_foundation::PresentationAddress;
use web_time::Instant;

/// How long an application stays out of reach before a window comes up: a panel that
/// starts again is back sooner, and so is the watcher an application started hidden
/// asks for its icon.
const GRACE: Duration = Duration::from_secs(3);

/// Which windows are hidden, and since when nothing else reaches the application.
#[derive(Debug, Default)]
pub(in crate::app) struct OutOfReach {
    /// The hidden windows, the one hidden last at the end.
    hidden: RefCell<Vec<PresentationAddress>>,
    since: Cell<Option<Instant>>,
}

impl OutOfReach {
    /// Look at `windows`, each with whether it is shown, at `now`: the window to
    /// show, once the application is out of reach for [`GRACE`]. The order in which
    /// the last window hid and the way back `is_lost` makes no difference.
    fn look(
        &self,
        windows: &[(PresentationAddress, bool)],
        is_lost: bool,
        now: Instant,
    ) -> Option<PresentationAddress> {
        let mut hidden = self.hidden.borrow_mut();
        let is_hidden = |address| windows.contains(&(address, false));
        hidden.retain(|address| is_hidden(*address));
        for (address, is_shown) in windows {
            if !is_shown && !hidden.contains(address) {
                hidden.push(*address);
            }
        }
        let is_out_of_reach = is_lost && hidden.len() == windows.len();
        let Some(last) = hidden.last().copied().filter(|_| is_out_of_reach) else {
            self.since.set(None);
            return None;
        };
        let since = self.since.get().unwrap_or(now);
        let is_due = now.saturating_duration_since(since) >= GRACE;
        // A window that refuses to be shown is asked again after as long.
        self.since.set(Some(if is_due { now } else { since }));
        is_due.then_some(last)
    }

    /// When the owner looks again without being woken.
    pub(in crate::app) fn next_due(&self) -> Option<Instant> {
        self.since.get().and_then(|since| since.checked_add(GRACE))
    }
}

/// The owner's turn shows the window hidden last of an application nothing else
/// reaches any more.
///
/// Not on macOS: the Dock and a second launch ask an application there to reopen, and
/// the windows of one the user hid as a whole read as hidden.
pub(super) fn serve_way_back() {
    if cfg!(target_os = "macos") {
        return;
    }
    let (host, bridge) = super::host::APP_RUNTIME.with(|slot| {
        let state = slot.borrow();
        (state.installed_host.clone(), state.host_bridge())
    });
    let way_back = bridge.way_back();
    // Most applications have no icon to close to.
    if !way_back.was_offered() {
        return;
    }
    let windows = host.displays().followed_windows();
    let shown: Vec<_> = (windows.iter())
        .map(|(address, window)| (*address, window.state().visible))
        .collect();
    let Some(due) = host
        .out_of_reach()
        .look(&shown, way_back.is_lost(), super::run_clock::now())
    else {
        return;
    };
    let Some((_, window)) = windows.iter().find(|(address, _)| *address == due) else {
        return;
    };
    tracing::info!("nothing else reaches the application: a hidden window is shown");
    if let Err(error) = flui_platform::WindowCommand::Show.admit_and_apply(&**window) {
        tracing::warn!(%error, "a hidden window could not be shown again");
    }
}

#[cfg(all(
    test,
    feature = "testing",
    not(any(target_vendor = "apple", target_os = "android", target_arch = "wasm32"))
))]
mod tests {
    use std::time::Duration;

    use flui_foundation::{ManualClock, MonotonicClock as _, PresentationId, UiRuntimeId};
    use flui_native::testing::{HeadlessHostWindow, HeadlessPlatform};
    use flui_platform::{PlatformWindow as _, WindowCommand};
    use flui_widgets::SizedBox;

    use super::{GRACE, Instant, OutOfReach, PresentationAddress};
    use crate::Application;
    use crate::app::runner::host::APP_RUNTIME;
    use crate::testing::{HeadlessRun, HeadlessRunHandle};

    /// A run with one window, its clock, and the window.
    fn started() -> (HeadlessRunHandle, ManualClock, HeadlessHostWindow) {
        let clock = ManualClock::new();
        let run = HeadlessRun::start_on_clock(
            Application::new(),
            SizedBox::new(10.0, 10.0),
            HeadlessPlatform::new(),
            clock.clone(),
        );
        run.run_owner_turn();
        let window = run.open_windows().remove(0);
        assert!(window.state().visible, "the window drew its first frame");
        (run, clock, window)
    }

    fn way_back() -> flui_platform::capability::WayBack {
        APP_RUNTIME.with(|slot| slot.borrow().host_bridge().way_back())
    }

    fn hide(window: &HeadlessHostWindow) {
        WindowCommand::Hide
            .admit_and_apply(window)
            .expect("a headless window hides");
    }

    /// Turn the owner until just before the grace is over, and at its end, as the
    /// loop's deadline asks; and answer whether the window is shown at each.
    fn after_the_grace(
        run: &HeadlessRunHandle,
        clock: &ManualClock,
        window: &HeadlessHostWindow,
    ) -> [bool; 2] {
        const SHORT: Duration = Duration::from_millis(1);
        run.run_owner_turn();
        [GRACE.saturating_sub(SHORT), SHORT].map(|passed| {
            clock.advance(passed);
            run.run_owner_turn_at(clock.now());
            window.state().visible
        })
    }

    /// An application closed to its icon shows its window again once the icon is
    /// gone for good, in whichever order the two happen, and a panel that comes back in
    /// time leaves it hidden.
    ///
    /// Red-check: drop `serve_way_back` from the owner's turn, and the window stays hidden.
    /// ```diff
    /// src/app/runner/host.rs
    /// -                commands.contain(super::way_back::serve_way_back);
    /// ```
    /// Red-check: drop the wait from `AppRuntime::turn_deadline`, and the window stays hidden.
    /// ```diff
    /// src/app/runtime.rs
    /// -            .chain([clipboard, raster_turn, way_back, background, freeing])
    /// +            .chain([clipboard, raster_turn, background, freeing])
    /// ```
    /// Red-check: count from the first time the way back was lost, and one that came back in between
    /// shows it too early.
    /// ```diff
    /// src/app/runner/way_back.rs
    /// -            self.since.set(None);
    /// ```
    #[test]
    fn a_hidden_window_is_shown_once_nothing_else_reaches_the_application() {
        for icon_goes_first in [false, true] {
            let (run, clock, window) = started();
            let icon = way_back().reachable();
            icon.set(true);
            if icon_goes_first {
                icon.set(false);
                assert_eq!(after_the_grace(&run, &clock, &window), [true, true]);
                hide(&window);
            } else {
                hide(&window);
                let looks = after_the_grace(&run, &clock, &window);
                assert_eq!(looks, [false, false], "it has its icon");
                // The panel starts again.
                icon.set(false);
                run.run_owner_turn();
                clock.advance(GRACE / 2);
                icon.set(true);
                run.run_owner_turn();
                icon.set(false);
            }
            let looks = after_the_grace(&run, &clock, &window);
            assert_eq!(looks, [false, true], "the icon first: {icon_goes_first}");
            run.run_owner_turn();
            clock.advance(GRACE);
            hide(&window);
            let looks = after_the_grace(&run, &clock, &window);
            assert_eq!(looks, [false, true], "a second time it waits as long");
        }
    }

    /// A window the user still sees is a way back to the ones that are hidden, and the
    /// wait starts once it hides too.
    #[test]
    fn a_window_that_is_shown_keeps_the_others_hidden() {
        let runtime = UiRuntimeId::new(1);
        let window = |n| PresentationAddress {
            ui_runtime_id: runtime,
            presentation_id: PresentationId::new(n),
        };
        let (one, other) = (window(1), window(2));
        let (looks, start) = (OutOfReach::default(), Instant::now());
        let hidden_at = start + GRACE * 2;
        for now in [start, start + GRACE, hidden_at] {
            assert_eq!(looks.look(&[(one, false), (other, true)], true, now), None);
            assert_eq!(looks.next_due(), None);
        }
        let both = [(one, false), (other, false)];
        assert_eq!(looks.look(&both, true, hidden_at), None);
        assert_eq!(looks.next_due(), Some(hidden_at + GRACE));
        assert_eq!(looks.look(&both, true, hidden_at + GRACE), Some(other));
    }

    /// An application that never had an icon keeps the windows it hides hidden: it
    /// may wait for a shortcut.
    #[test]
    fn a_hidden_window_of_an_application_without_an_icon_stays_hidden() {
        let (run, clock, window) = started();
        hide(&window);
        let looks = after_the_grace(&run, &clock, &window);
        assert_eq!(looks, [false, false]);
    }
}

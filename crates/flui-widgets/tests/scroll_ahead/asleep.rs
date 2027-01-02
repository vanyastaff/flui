//! The application makes no frame of a run that the window shows by itself (ADR-0641): it is asked for
//! one where rows are to be laid out, where the run ends and where somebody hears each step.

use super::*;

/// The refreshes in which a fling of [`App::fling`] has come to rest.
const COAST: usize = 420;

impl App {
    /// The window refreshes once more, and the application makes a frame if it is asked for one by then.
    fn refresh(&mut self) -> bool {
        self.host.advance(REFRESH);
        let asked = (self.host.unsettled_causes().wake())
            .is_some_and(|at| at <= flui_foundation::MonotonicClock::now(self.host.clock()));
        if asked {
            let _ = self.host.pump(Duration::ZERO);
        }
        asked
    }

    /// How many frames `refreshes` of the window make.
    fn frames_in(&mut self, refreshes: usize) -> usize {
        (0..refreshes).filter(|_| self.refresh()).count()
    }
}

/// A fling is drawn refresh by refresh as an application draws it that makes each frame, with a frame
/// at one refresh of four, and ends where it does. The last step of a run, at which it snaps to its end
/// from less than a pixel away, may be seen one refresh sooner: the path goes there between two samples.
///
/// Red-check: ask for each frame.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -        (sleeps.then(|| next_frame_at(&self.controller.position()))).flatten()
/// +        (sleeps.then(|| next_frame_at(&self.controller.position()))).flatten().filter(|_| false)
/// ```
#[test]
pub(crate) fn a_coast_is_shown_whole_with_few_frames() {
    let mut on_time = App::running(&App::fling, 1);
    let mut app = App::running(&App::fling, 1);
    let (mut frames, mut snaps) = (0, 0);
    let mut sooner: Option<Vec<String>> = None;
    for refresh in 0..COAST {
        on_time.pump(1);
        frames += usize::from(app.refresh());
        let at = on_time.now();
        let (shown, each_frame) = (app.picture(at).content, on_time.picture(at).content);
        if let Some(sooner) = sooner.take() {
            assert_eq!(sooner, each_frame, "refresh {refresh}: no later step");
        }
        if shown != each_frame {
            snaps += 1;
            sooner = Some(shown);
        }
    }
    assert!(snaps <= 1, "{snaps} steps were seen sooner");
    assert_eq!(app.controller.pixels(), on_time.controller.pixels());
    assert!(!app.controller.position().is_scrolling(), "the coast ended");
    assert!(frames * 4 <= COAST, "{frames} frames in {COAST} refreshes");
    assert_eq!(app.frames_in(20), 0, "nothing is left to draw");
}

/// However long it has slept, an application that is busy for 200 ms from then on stops no list, even
/// where the freeze begins right before the refresh that would have brought its frame: the
/// rows and the path reach as far.
///
/// Red-check: promise a little less.
/// ```diff
/// src/scroll/run_path.rs
/// -        path.with_frames_on_demand(SPARE)
/// +        path.with_frames_on_demand(SPARE - STEP)
/// ```
#[test]
pub(crate) fn a_freeze_that_begins_in_a_sleep_stops_no_list() {
    let mut app = App::running(&App::fling, 1);
    let mut slept = 0;
    for refresh in 0..COAST / 2 {
        if app.refresh() {
            continue;
        }
        slept += 1;
        let Some(track) = app.controller.position().track() else {
            continue;
        };
        let freeze_ends = (app.now()).saturating_add(REFRESH + Duration::from_millis(200));
        let goes_on = track.path().velocity_at(freeze_ends) == 0.0
            || track.offset_at(freeze_ends)
                > track.offset_at((app.now()).saturating_add(REFRESH + Duration::from_millis(199)));
        assert!(goes_on, "refresh {refresh}");
    }
    assert!(slept > COAST / 4, "slept {slept} refreshes");
}

/// Who listens to the offset hears it at each refresh.
///
/// Red-check: count nobody who listens.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -        let is_heard = position.is_heard_at_each_step() || self.env.motion.borrow().is_some();
/// +        let is_heard = self.env.motion.borrow().is_some();
/// ```
#[test]
pub(crate) fn a_listener_hears_each_step_of_a_coast() {
    let mut app = App::running(&App::fling, 1);
    let heard = Rc::new(Cell::new(0));
    let counted = Rc::clone(&heard);
    let listening =
        (app.controller.listenable()).listen(Rc::new(move || counted.set(counted.get() + 1)));
    app.pump(1);
    heard.set(0);
    assert_eq!(app.frames_in(30), 30);
    assert_eq!(heard.get(), 30, "each of them a step");
    drop(listening);
    app.pump(1);
    assert!(app.frames_in(30) < 15, "nobody listens any more");
}

/// One that comes to listen while the application sleeps hears each step from the next frame on, and
/// that frame is at most a tenth of a second away.
#[test]
pub(crate) fn a_listener_that_comes_in_a_sleep_hears_the_rest() {
    let mut app = App::running(&App::fling, 20);
    let heard = Rc::new(Cell::new(0));
    let counted = Rc::clone(&heard);
    let _listening =
        (app.controller.listenable()).listen(Rc::new(move || counted.set(counted.get() + 1)));
    let first = (0..10).position(|_| app.refresh());
    assert!(first.is_some_and(|first| first < 7), "{first:?}");
    assert_eq!(app.frames_in(20), 20);
}

/// The easing of a wheel takes a click to the row under it, so the tree lays it out at each refresh.
#[test]
pub(crate) fn the_easing_of_a_wheel_makes_each_frame() {
    let mut app = App::running(&|app| app.wheel(ScrollPrecision::Notched, 400.0), 2);
    assert_eq!(app.frames_in(5), 5);
}

/// A finger that comes down between two frames stops the list where the window shows it, from the first
/// refresh on that the window drew without one.
#[test]
pub(crate) fn a_press_in_a_sleep_catches_the_list_where_it_is_shown() {
    for more in [0, 1, 3] {
        let mut app = App::running(&App::fling, 20);
        while app.refresh() {}
        app.busy(more);
        let shown = app.offset_shown();
        assert!(shown > app.controller.pixels(), "{more}: it went on");
        app.down(PointerKind::Touch, 300.0);
        let stands = app.controller.pixels();
        assert!(
            (shown..shown + 60.0).contains(&stands),
            "{more}: {shown}, {stands}"
        );
        app.pump(1);
        assert_eq!(app.offset_shown(), stands);
    }
}

/// A run that takes the place of another while the application sleeps begins with the next frame.
#[test]
pub(crate) fn a_run_begun_in_a_sleep_has_the_next_frame() {
    let mut app = App::running(&App::fling, 20);
    while app.refresh() {}
    app.animate_to(300.0, 200);
    assert!(app.refresh(), "its first frame");
    let _ = app.frames_in(60);
    assert_eq!(app.controller.pixels(), 300.0);
}

/// A mouse that moves over a list that coasts is over a row at each frame, and goes from one row to the
/// next once: what a move meets in a sleep, before the frame it asks for, is neither left nor entered.
///
/// Red-check: take what the list keeps for what lies under the mouse.
/// ```diff
/// /crates/flui-interaction/src/pointer/mouse_tracker.rs
/// -            awaits_frame: hit_test_result.awaits_frame(),
/// +            awaits_frame: false,
/// ```
#[test]
pub(crate) fn a_mouse_over_a_coast_leaves_no_row_it_is_still_over() {
    let crossed = Rc::new(RefCell::new(Vec::new()));
    let list = {
        let crossed = Rc::clone(&crossed);
        move |controller: &ScrollController, _: &Rc<Cell<u32>>| {
            let crossed = Rc::clone(&crossed);
            let hovered = move |index: usize| {
                let (enters, leaves) = (Rc::clone(&crossed), Rc::clone(&crossed));
                MouseRegion::new()
                    .on_enter(move |_, _, _| enters.borrow_mut().push((index, true)))
                    .on_exit(move |_, _, _| leaves.borrow_mut().push((index, false)))
                    .child(row(index))
                    .boxed()
            };
            let rows = SliverList::new(500, ROW, Rc::new(move |index| Some(hovered(index))));
            CustomScrollView::new((rows,))
                .controller(controller.clone())
                .boxed()
        }
    };
    let mut app = App::showing(&list, &App::fling, 20);
    let mut over: Option<usize> = None;
    let (mut rows, mut in_a_sleep) = (0, 0);
    for refresh in 0..180 {
        let asleep = !app.refresh();
        if refresh % 4 != 0 {
            continue;
        }
        in_a_sleep += usize::from(asleep);
        app.send(PointerEvent::Move(PointerMove::new(
            App::pointer(PointerKind::Mouse),
            PointerButtons::NONE,
            app.sample(200.0 + f64::from(refresh) * 0.1),
        )));
        let _ = app.host.pump(Duration::ZERO);
        let mut left = None;
        for (index, enters) in crossed.borrow_mut().drain(..) {
            if enters {
                assert_ne!(left, Some(index), "refresh {refresh}: entered again");
                rows += 1;
                over = Some(index);
            } else {
                left = Some(index);
                over = over.filter(|over| *over != index);
            }
        }
        assert!(
            over.is_some(),
            "refresh {refresh}: a row is under the mouse"
        );
    }
    assert!(in_a_sleep > 20 && rows > 10, "{in_a_sleep}, {rows}");
}

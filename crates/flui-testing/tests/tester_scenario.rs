//! The scenario `Tester` over its headless connection (ADR-0400): a read runs no frame, a chord
//! leaves a key a gesture holds as it was, and the end of a test runs or skips its checks as
//! §7 says, losing no failure.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flui_animation::{AnimationController, DrivenController, RepeatMode};
use flui_foundation::geometry::Size;
use flui_interaction::focus::KeyEventResult;
use flui_platform::input::keyboard::{Key, KeyEvent, KeyPress, KeyState, Modifiers};
use flui_protocol::client::{Connection as _, EndChecks};
use flui_protocol::input::{ActionSequence, GestureOptions};
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_testing::drop_ledger::DropSentinel;
use flui_testing::fixture::SharedSignal;
use flui_testing::log_capture::{CapturedLog, capture};
use flui_testing::scenario::gesture::{Gesture, Keys};
use flui_testing::scenario::{
    Headless, Target, TestError, TestReport, TestWindow, Tester, find, matcher,
};
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::*;
use flui_widgets::{Center, Column, CustomPaint, SizedBox, Text};

/// Shows the number a test sets, as text.
#[derive(Clone, StatefulView)]
struct NumberText {
    number: SharedSignal<u32>,
}

struct NumberTextState {
    number: Signal<u32>,
}

impl StatefulView for NumberText {
    type State = NumberTextState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NumberTextState {
            number: self.number.bind(ctx),
        }
    }
}

impl ViewState<NumberText> for NumberTextState {
    fn build(&self, _view: &NumberText, ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.number.get(ctx).to_string())
    }
}

/// A widget whose disposal hands its running controller to the test instead of disposing it:
/// the ticker it leaves keeps the application busy once the root is unmounted.
#[derive(Clone, StatefulView)]
struct LeftTicking {
    kept: Rc<RefCell<Vec<DrivenController>>>,
}

struct LeftTickingState {
    controller: Option<DrivenController>,
    kept: Rc<RefCell<Vec<DrivenController>>>,
}

impl StatefulView for LeftTicking {
    type State = LeftTickingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LeftTickingState {
            controller: Some(AnimationController::builder(Duration::from_secs(1)).build_on(None)),
            kept: Rc::clone(&self.kept),
        }
    }
}

impl ViewState<LeftTicking> for LeftTickingState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let controller = self
            .controller
            .as_mut()
            .expect("the controller is held until disposal");
        controller
            .rebind(AnimationRegistryScope::maybe_of(ctx).as_ref())
            .expect("the window's frame registry takes the controller");
        let _ = controller.controller().repeat(RepeatMode::Restart);
    }

    fn build(&self, _view: &LeftTicking, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("Ticking")
    }

    fn dispose(&mut self) {
        if let Some(controller) = self.controller.take() {
            self.kept.borrow_mut().push(controller);
        }
    }
}

/// A key event as `down`/`up`/`repeat`, its key, and `^` for each of Control and Shift held.
fn described(event: &KeyEvent) -> String {
    let state = match event.state {
        KeyState::Down(KeyPress::AutoRepeat) => "repeat",
        KeyState::Down(_) => "down",
        KeyState::Up => "up",
    };
    let key = match &event.key {
        Key::Named(named) => named.as_str().to_owned(),
        Key::Character(text) => text.as_str().to_owned(),
        other => format!("{other:?}"),
    };
    let held = [Modifiers::CONTROL, Modifiers::SHIFT]
        .into_iter()
        .filter(|modifier| event.modifiers.contains(*modifier))
        .count();
    format!("{state} {key}{}", "^".repeat(held))
}

/// What a focused element heard, each key event [`described`].
fn key_log() -> (Tester, Rc<RefCell<Vec<String>>>) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&log);
    let t = Tester::mount(
        flui_widgets::Focus::new(SizedBox::new(40.0, 40.0))
            .autofocus(true)
            .on_key_event(move |_ctx, event| {
                heard.borrow_mut().push(described(event));
                KeyEventResult::Handled
            }),
    );
    (t, log)
}

/// Records every key event its window's focus manager dispatches, [`described`], through a
/// global key handler that lives as long as the window: unlike a focused element, it still
/// hears the keys released after the root is unmounted.
#[derive(Clone, StatefulView)]
struct WindowKeys {
    heard: Rc<RefCell<Vec<String>>>,
}

struct WindowKeysState {
    heard: Rc<RefCell<Vec<String>>>,
}

impl StatefulView for WindowKeys {
    type State = WindowKeysState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        WindowKeysState {
            heard: Rc::clone(&self.heard),
        }
    }
}

impl ViewState<WindowKeys> for WindowKeysState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let heard = Rc::clone(&self.heard);
        ctx.focus_manager()
            .add_global_key_handler(Rc::new(move |event: &KeyEvent| {
                heard.borrow_mut().push(described(event));
                KeyEventResult::Ignored
            }));
    }

    fn build(&self, _view: &WindowKeys, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(40.0, 40.0)
    }
}

/// Shift pressed by a gesture of the test's own, and left down when it ends.
fn shift_down() -> ActionSequence {
    Gesture::new().keys(Keys::new().down("Shift")).build()
}

/// The checks the end of a test reported as not passed, by name.
fn unpassed_checks(log: &CapturedLog) -> Vec<String> {
    log.records()
        .iter()
        .filter(|record| record.message == "an end check did not pass")
        .filter_map(|record| record.field("check").map(str::to_owned))
        .collect()
}

/// Why the end checks did not run, when the end said so.
fn skipped_because(log: &CapturedLog) -> Option<String> {
    log.records()
        .iter()
        .find(|record| record.message == "the end checks did not run")
        .and_then(|record| record.field("reason").map(str::to_owned))
}

/// A read is an owner turn with no frame (ADR-0400 §4): with a frame due, the read leaves the
/// frame number where it was and reads the tree that frame has not replaced yet.
///
/// Fails against a read that runs the frame loop to get its answer.
#[test]
fn a_read_leaves_the_frame_number_unchanged() {
    let number = SharedSignal::new(10);
    let mut t = Tester::mount(NumberText {
        number: number.clone(),
    });
    number.set(12);
    let before = t.connection().now().frame;
    let node = t.read(&find::text("10"));
    assert_eq!(node.name.as_deref(), Some("10"));
    assert_eq!(
        t.connection().now().frame,
        before,
        "a read presents no frame, though one is due"
    );
    t.pump();
    t.expect(&find::text("12"), matcher::exists());
    assert!(t.connection().now().frame > before, "the frame was due");
}

/// A verb that raised and whose panic the test caught poisons the tester: `Drop` checks
/// nothing, says why, and the failure is the panic's.
///
/// Fails against a tester whose raise does not poison it: its `Drop` would run the checks and
/// report the ticker the test left.
#[test]
fn a_caught_panic_then_drop_skips_the_end_checks() {
    let kept = Rc::new(RefCell::new(Vec::new()));
    let ((), log) = capture(|| {
        let mut t = Tester::mount(LeftTicking {
            kept: Rc::clone(&kept),
        });
        let caught = flui_foundation::panic::catch(|| t.read(&find::text("Missing")));
        let payload = caught.expect_err("a read of a missing text raises");
        let message = payload.text().expect("a raised error panics with its text");
        assert!(
            message.contains("Missing"),
            "the panic is the failure: {message}"
        );
        drop(t);
    });
    let skipped = skipped_because(&log).expect("the end says its checks did not run");
    assert!(
        skipped.contains("poisoned") && skipped.contains("Missing"),
        "the reason names the poison and the first failure: {skipped}"
    );
    assert_eq!(unpassed_checks(&log), Vec::<String>::new());
}

/// An error a `try_` verb returned, travelling through `?`, is alive when the tester drops:
/// `Drop` checks nothing, and the error reaches the caller.
///
/// Fails against a report that does not count a returned error as alive.
#[test]
fn an_error_through_the_question_mark_then_drop_skips_the_end_checks() {
    fn body(kept: &Rc<RefCell<Vec<DrivenController>>>) -> Result<(), TestError> {
        let mut t = Tester::mount(LeftTicking {
            kept: Rc::clone(kept),
        });
        t.try_read(&find::text("Missing"))?;
        Ok(())
    }

    let kept = Rc::new(RefCell::new(Vec::new()));
    let (result, log) = capture(|| body(&kept));
    assert!(
        matches!(result, Err(TestError::NotFound { .. })),
        "the error reaches the caller: {result:?}"
    );
    let skipped = skipped_because(&log).expect("the end says its checks did not run");
    assert!(skipped.contains("still alive"), "{skipped}");
    assert_eq!(unpassed_checks(&log), Vec::<String>::new());
}

/// An error the test expected and dropped leaves the tester whole: `Drop` runs the end checks,
/// which find the ticker the root left running while the runtime is still alive.
///
/// Fails against an end that skips its checks for an error no longer alive, and against an end
/// check that reads the list after the runtime retired.
#[test]
fn an_expected_error_dropped_before_a_leaked_ticker_reports_the_ticker() {
    let kept = Rc::new(RefCell::new(Vec::new()));
    let ((), log) = capture(|| {
        let mut t = Tester::mount(LeftTicking {
            kept: Rc::clone(&kept),
        });
        assert!(t.try_read(&find::text("Missing")).is_err());
        drop(t);
    });
    assert_eq!(skipped_because(&log), None);
    assert!(
        unpassed_checks(&log)
            .iter()
            .any(|check| check == "left_behind"),
        "the leaked ticker fails the end: {:?}",
        unpassed_checks(&log)
    );
    assert_eq!(
        kept.borrow().len(),
        1,
        "the widget left its controller running"
    );
}

/// A gesture that leaves a key down holds it in the agent's lease: the end of the test releases
/// it, the window hears the key come up before it closes, and the end checks pass.
///
/// Fails against an end that keeps the lease, or that drops it but runs no turn to play the
/// release it queued.
#[test]
fn a_test_that_ends_holding_a_key_passes_its_end_checks() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount(WindowKeys {
        heard: Rc::clone(&heard),
    });
    t.perform(&shift_down());
    assert_eq!(*heard.borrow(), ["down Shift^"]);
    if let Err(report) = t.try_finish() {
        panic!("{report}");
    }
    assert_eq!(
        *heard.borrow(),
        ["down Shift^", "up Shift"],
        "the end releases the key the test left down"
    );
}

/// A chord naming a key a gesture holds leaves that key as it was: no second down, no repeat,
/// and no release (ADR-0400 §2); the other keys of the chord are pressed and released.
///
/// Fails against a chord that presses each of its keys whatever the lease holds.
#[test]
fn a_chord_after_a_gesture_that_left_a_key_down_sends_no_second_press() {
    let (mut t, log) = key_log();
    t.perform(&shift_down());
    t.press_keys(&["Shift+Tab"]);
    assert_eq!(*log.borrow(), ["down Shift^", "down Tab^", "up Tab^"]);
}

/// The end-check names a [`TestReport`] lists.
fn report_checks(report: &TestReport) -> Vec<String> {
    report
        .unpassed
        .iter()
        .map(|unpassed| unpassed.check().name.clone())
        .collect()
}

/// An error a `try_` verb returned skips the end checks only while the tester drops, where it
/// may be on its way out through `?`. An explicit finish is the test saying it is done: it runs
/// the checks beside a kept error, and they find the ticker the root left.
///
/// Fails against an end that skips its checks for a kept error on every exit.
#[test]
fn a_kept_error_skips_the_end_checks_only_when_the_tester_drops() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum End {
        Finish,
        Drop,
    }
    let rows = [
        ("kept, finish", true, End::Finish, true),
        ("kept, drop", true, End::Drop, false),
        ("dropped, finish", false, End::Finish, true),
        ("dropped, drop", false, End::Drop, true),
    ];
    for (row, keep, end, checked) in rows {
        let kept = Rc::new(RefCell::new(Vec::new()));
        let (checks, log) = capture(|| {
            let mut t = Tester::mount(LeftTicking {
                kept: Rc::clone(&kept),
            });
            let error = t
                .try_read(&find::text("Missing"))
                .expect_err("nothing is named so");
            let held = keep.then_some(error);
            let checks = match end {
                End::Finish => {
                    let report = t.try_finish().expect_err("the ticker fails the end");
                    report_checks(&report)
                }
                End::Drop => {
                    drop(t);
                    Vec::new()
                }
            };
            drop(held);
            checks
        });
        let ran = match end {
            End::Finish => checks.iter().any(|check| check == "left_behind"),
            End::Drop => unpassed_checks(&log)
                .iter()
                .any(|check| check == "left_behind"),
        };
        assert_eq!(ran, checked, "{row}: whether the end checks ran");
        assert_eq!(
            skipped_because(&log).is_some(),
            end == End::Drop && !checked,
            "{row}: whether the end says it skipped"
        );
    }
}

/// Holds the [`DropSentinel`] the test hands it, and lets it go as it is disposed.
#[derive(Clone, StatefulView)]
struct Holding {
    slot: Rc<RefCell<Option<DropSentinel>>>,
}

struct HoldingState {
    slot: Rc<RefCell<Option<DropSentinel>>>,
}

impl StatefulView for Holding {
    type State = HoldingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        HoldingState {
            slot: Rc::clone(&self.slot),
        }
    }
}

impl ViewState<Holding> for HoldingState {
    fn build(&self, _view: &Holding, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("Holding")
    }

    fn dispose(&mut self) {
        drop(self.slot.borrow_mut().take());
    }
}

/// The end unmounts the root before it reads the ledger: a sentinel the tree holds until it is
/// disposed is dropped by then, and one the test keeps is reported as not dropped.
///
/// Fails against an end that reads the ledger before it unmounts the root, or never unmounts it.
#[test]
fn the_end_reads_the_ledger_after_the_root_is_unmounted() {
    for (row, test_keeps, clean) in [
        ("the tree holds it", false, true),
        ("the test keeps it", true, false),
    ] {
        let slot = Rc::new(RefCell::new(None));
        let t = Tester::mount(Holding {
            slot: Rc::clone(&slot),
        });
        let sentinel = t.ledger().plant();
        let kept = if test_keeps {
            Some(sentinel)
        } else {
            *slot.borrow_mut() = Some(sentinel);
            None
        };
        let result = t.try_finish();
        match result {
            Ok(()) => assert!(clean, "{row}: the end passed"),
            Err(report) => {
                assert!(!clean, "{row}: {report}");
                assert_eq!(report_checks(&report), ["drop_ledger"], "{row}: {report}");
            }
        }
        drop(kept);
    }
}

/// A test body that panics with a live tester unwinds through its `Drop`: the end checks do not
/// run, the process does not abort, and the panic that reaches the test is the body's own. The
/// body runs on a thread of its own, so the panic is a real unwind out of the body.
///
/// Fails against an end that runs its checks while the thread unwinds: it reports the ticker the
/// body's root left.
#[test]
fn a_test_that_panics_with_a_live_tester_keeps_its_own_failure() {
    let (message, skipped, unpassed) = std::thread::spawn(|| {
        let (caught, log) = capture(|| {
            flui_foundation::panic::catch(|| {
                let kept = Rc::new(RefCell::new(Vec::new()));
                let _t = Tester::mount(LeftTicking {
                    kept: Rc::clone(&kept),
                });
                panic!("the body's own failure");
            })
        });
        let payload = caught.expect_err("the body panics");
        let message = payload.text().unwrap_or_default().to_owned();
        (message, skipped_because(&log), unpassed_checks(&log))
    })
    .join()
    .expect("the thread ends without an abort or a second panic");
    assert_eq!(message, "the body's own failure");
    assert!(
        skipped
            .as_deref()
            .is_some_and(|reason| reason.contains("unwinding")),
        "{skipped:?}"
    );
    assert_eq!(unpassed, Vec::<String>::new());
}

/// `finish_unchecked` ends the test without its checks, saying why: the ticker its root left
/// fails nothing.
///
/// Fails against a `finish_unchecked` that runs the checks.
#[test]
fn finish_unchecked_ends_without_the_checks_and_says_why() {
    let kept = Rc::new(RefCell::new(Vec::new()));
    let ((), log) = capture(|| {
        let t = Tester::mount(LeftTicking {
            kept: Rc::clone(&kept),
        });
        t.finish_unchecked("the widget keeps its ticker on purpose");
    });
    assert!(
        log.records().iter().any(|record| {
            record.message == "a test ended without its end checks"
                && record.field("reason") == Some("the widget keeps its ticker on purpose")
        }),
        "{log}"
    );
    assert_eq!(unpassed_checks(&log), Vec::<String>::new());
}

/// A find nothing matches lists the elements whose name holds the text sought, or is one of its
/// words: "Save draft" for "draft" and "Save" for "Save changes", never "e", whose letter merely
/// occurs in the find's description, and nothing for an empty text, which every name holds.
///
/// Fails against candidates chosen by comparing names with the debug form of the find, against
/// one that drops the word branch, and against one that keeps an empty text.
#[test]
fn a_missing_text_lists_the_elements_that_share_its_text() {
    let rows: [(&str, &[&str], &[&str]); 3] = [
        ("draft", &["\"Save draft\""], &["\"e\"", "\"Save\""]),
        ("Save changes", &["\"Save\""], &["\"e\"", "\"Save draft\""]),
        ("", &[], &["\"Save\"", "\"Save draft\"", "\"e\""]),
    ];
    let mut t = Tester::mount(flui_widgets::Column::new((
        Text::new("Save draft"),
        Text::new("Save"),
        Text::new("e"),
    )));
    for (sought, listed, unlisted) in rows {
        let Err(TestError::NotFound { diagnosis, .. }) = t.try_read(&find::text(sought)) else {
            panic!("nothing is named {sought:?}");
        };
        let candidates = diagnosis.candidates.clone();
        drop(diagnosis);
        for name in listed {
            assert!(
                candidates.iter().any(|line| line.contains(name)),
                "{sought:?} lists {name}: {candidates:?}"
            );
        }
        for name in unlisted {
            assert!(
                !candidates.iter().any(|line| line.contains(name)),
                "{sought:?} does not list {name}: {candidates:?}"
            );
        }
    }
    t.finish();
}

/// A strict read over more matches than it names reports how many match, though it asks the
/// window for no more than it names. (The bound on what the window sends is not observable
/// through the tester: a read without it names the same candidates.)
///
/// Fails against a strict read that counts only the matches reported.
#[test]
fn an_ambiguous_read_counts_every_match_and_names_ten() {
    let rows: Vec<BoxedView> = (0..12)
        .map(|_| Text::new("Row").into_view().boxed())
        .collect();
    let mut t = Tester::mount(flui_widgets::Column::new(rows));
    let Err(TestError::Ambiguous {
        matched, diagnosis, ..
    }) = t.try_read(&find::text("Row"))
    else {
        panic!("twelve elements are named \"Row\"");
    };
    assert_eq!(matched, 12);
    assert_eq!(diagnosis.candidates.len(), 10);
    drop(diagnosis);
    t.finish();
}

/// A soft failure a panic in the `checks` body left unraised is written to the test's output when
/// the test ends with `finish_unchecked`, which runs no end checks but loses no failure.
///
/// Fails against a `finish_unchecked` that drops the report's soft failures.
#[test]
fn finish_unchecked_writes_a_soft_failure_left_unraised() {
    let ((), log) = capture(|| {
        let mut t = Tester::mount(Text::new("Shown"));
        let caught = flui_foundation::panic::catch(|| {
            t.checks(|c| {
                c.expect(&find::text("Missing"), matcher::exists());
                panic!("the body fails after a soft failure");
            });
        });
        assert!(caught.is_err());
        t.finish_unchecked("the body's panic is the failure under test");
    });
    let unraised: Vec<&str> = log
        .records()
        .iter()
        .filter(|record| record.message == "a soft failure was never raised")
        .filter_map(|record| record.field("failure"))
        .collect();
    assert!(
        unraised.len() == 1 && unraised[0].contains("Missing"),
        "{log}"
    );
}

/// A value whose destructor panics: what an application's state may hold.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("a drop failed");
    }
}

/// Holds a [`PanicsOnDrop`] in its state, so the state's drop panics as the end unmounts it.
#[derive(Clone, StatefulView)]
struct PanicsOnDispose;

struct PanicsOnDisposeState {
    _held: PanicsOnDrop,
}

impl StatefulView for PanicsOnDispose {
    type State = PanicsOnDisposeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        PanicsOnDisposeState {
            _held: PanicsOnDrop,
        }
    }
}

impl ViewState<PanicsOnDispose> for PanicsOnDisposeState {
    fn build(&self, _view: &PanicsOnDispose, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("Disposing")
    }
}

/// A panic in the application's code as the end unmounts the root is the test's failure, raised
/// after the end still releases the key the test left down, and what the checks before it found
/// (an unnamed field failing the audit) is written to the test's output.
///
/// Fails against an end whose unmount unwinds past the release and the report of the audit.
#[test]
fn a_panic_as_the_root_unmounts_still_releases_and_keeps_the_audit() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let (caught, log) = capture(|| {
        let mut t = Tester::mount(flui_widgets::Column::new((
            WindowKeys {
                heard: Rc::clone(&heard),
            },
            PanicsOnDispose,
            SizedBox::new(200.0, 40.0).child(flui_widgets::EditableText::new(
                flui_widgets::TextEditingController::new(),
                flui_interaction::focus::FocusNode::with_debug_label("unnamed"),
            )),
        )));
        t.perform(&shift_down());
        flui_foundation::panic::catch(move || t.try_finish())
    });
    let payload = caught.expect_err("the drop's panic fails the end");
    let message = payload.text().unwrap_or_default().to_owned();
    assert!(message.contains("a drop failed"), "{message}");
    assert_eq!(
        *heard.borrow(),
        ["down Shift^", "up Shift"],
        "the end released the key after the panic"
    );
    assert_eq!(unpassed_checks(&log), ["audit"], "{log}");
}

/// The end of a tester with no agent runs the checks a host with no agent can (ADR-0400 §7): the
/// settle on the host's own loop, the ledger and what the unmount leaves behind; it audits
/// nothing, since only an agent reads the window's semantics.
///
/// Fails if that end skips a check, or audits a window whose semantics nothing collects.
#[test]
fn an_unobserved_end_settles_reads_the_ledger_and_names_what_is_left_behind() {
    let kept = Rc::new(RefCell::new(Vec::new()));
    let t = Tester::mount_unobserved(
        LeftTicking {
            kept: Rc::clone(&kept),
        },
        TestWindow::default(),
    );
    let sentinel = t.ledger().plant();
    let report = t
        .try_finish()
        .expect_err("a running ticker and a kept sentinel fail the end");
    assert_eq!(
        report_checks(&report),
        ["settle", "drop_ledger", "left_behind"],
        "{report}"
    );
    drop(sentinel);
    assert_eq!(
        kept.borrow().len(),
        1,
        "the widget left its controller running"
    );
}

/// Paints nothing, and panics in paint when it holds `true`.
#[derive(Debug)]
struct FailingPaint(bool);

impl CustomPainter for FailingPaint {
    fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {
        assert!(!self.0, "the painter panics");
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn std::any::Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old.0 != self.0)
    }

    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        None
    }
}

/// A widget whose paint panics once `fail` is set, and whose disposal sets `disposed`.
#[derive(Clone, StatefulView)]
struct FailsLater {
    fail: SharedSignal<bool>,
    disposed: Rc<std::cell::Cell<bool>>,
}

struct FailsLaterState {
    fail: Signal<bool>,
    disposed: Rc<std::cell::Cell<bool>>,
}

impl StatefulView for FailsLater {
    type State = FailsLaterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FailsLaterState {
            fail: self.fail.bind(ctx),
            disposed: Rc::clone(&self.disposed),
        }
    }
}

impl ViewState<FailsLater> for FailsLaterState {
    fn build(&self, _view: &FailsLater, ctx: &dyn BuildContext) -> impl IntoView {
        CustomPaint::new()
            .painter(FailingPaint(self.fail.get(ctx)))
            .size(Size::new(20.0, 20.0))
    }

    fn dispose(&mut self) {
        self.disposed.set(true);
    }
}

/// A panic in the application's code while the end settles is held: the root is still unmounted,
/// so the state is disposed, and the panic is the one `finish` raises. On either depth of the
/// in-process connection.
///
/// Fails if the settle runs outside the end's containment, so its panic skips the unmount.
#[test]
fn a_panic_while_the_end_settles_still_unmounts_and_is_the_failure_raised() {
    for observed in [true, false] {
        let fail = SharedSignal::new(false);
        let disposed = Rc::new(std::cell::Cell::new(false));
        let view = FailsLater {
            fail: fail.clone(),
            disposed: Rc::clone(&disposed),
        };
        let caught = flui_foundation::panic::catch(|| {
            if observed {
                let t = Tester::mount(view);
                fail.set(true);
                t.finish();
            } else {
                let t = Tester::mount_unobserved(view, TestWindow::default());
                fail.set(true);
                t.finish();
            }
        });
        let payload = caught.expect_err("the settle's frame panics");
        let message = payload.text().unwrap_or_default().to_owned();
        let disposed = disposed.get();
        assert!(
            message.contains("panicked in paint: the painter panics"),
            "the application's panic is the failure (observed: {observed}): {message}"
        );
        assert!(disposed, "the root was unmounted (observed: {observed})");
    }
}

/// What the [`Counted`] roots of one test did: the states they created and disposed, and the
/// label each build showed.
#[derive(Default)]
struct Lifecycle {
    created: std::cell::Cell<u32>,
    disposed: std::cell::Cell<u32>,
    built: RefCell<Vec<&'static str>>,
}

/// Shows its label, counting in its [`Lifecycle`] each state it creates and disposes.
#[derive(Clone, StatefulView)]
struct Counted {
    label: &'static str,
    lifecycle: Rc<Lifecycle>,
}

struct CountedState {
    lifecycle: Rc<Lifecycle>,
}

impl StatefulView for Counted {
    type State = CountedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.lifecycle.created.set(self.lifecycle.created.get() + 1);
        CountedState {
            lifecycle: Rc::clone(&self.lifecycle),
        }
    }
}

impl ViewState<Counted> for CountedState {
    fn build(&self, view: &Counted, _ctx: &dyn BuildContext) -> impl IntoView {
        self.lifecycle.built.borrow_mut().push(view.label);
        Text::new(view.label)
    }

    fn dispose(&mut self) {
        self.lifecycle
            .disposed
            .set(self.lifecycle.disposed.get() + 1);
    }
}

/// A root of the type the test mounted updates the mounted element in place, as Flutter's
/// `pumpWidget` does: the state is the one created at the mount, and the frame `replace_root`
/// presented, read with no frame of its own, shows the new view's text.
///
/// Fails against a replacement that writes the slot without scheduling the slot root's rebuild
/// or without presenting a frame, and against one that remounts the tree.
#[test]
fn a_root_of_the_mounted_type_updates_in_place_and_keeps_its_state() {
    let lifecycle = Rc::new(Lifecycle::default());
    let mut t = Tester::mount(Counted {
        label: "First",
        lifecycle: Rc::clone(&lifecycle),
    });
    t.replace_root(Counted {
        label: "Second",
        lifecycle: Rc::clone(&lifecycle),
    });
    let shown = t.read(&find::text("Second"));
    assert_eq!(shown.name.as_deref(), Some("Second"));
    t.expect(&find::text("First"), matcher::gone());
    assert_eq!(
        (lifecycle.created.get(), lifecycle.disposed.get()),
        (1, 0),
        "the state created at the mount is the one kept"
    );
    t.finish();
    assert_eq!(
        lifecycle.disposed.get(),
        1,
        "the end disposes the kept state"
    );
}

/// A root of another type replaces the tree: the state of the one it replaces is disposed in
/// that frame, letting go of what it held, and the new tree is what a find reads.
///
/// Fails against a replacement that keeps the old tree, or that leaves its disposal to the end.
#[test]
fn a_root_of_another_type_replaces_the_tree_and_disposes_its_state() {
    let slot = Rc::new(RefCell::new(None));
    let mut t = Tester::mount(Holding {
        slot: Rc::clone(&slot),
    });
    *slot.borrow_mut() = Some(t.ledger().plant());
    t.replace_root(Text::new("Replaced"));
    assert_eq!(
        t.ledger().live(),
        0,
        "the replaced state let go of its sentinel as it was disposed"
    );
    let shown = t.read(&find::text("Replaced"));
    assert_eq!(shown.name.as_deref(), Some("Replaced"));
    t.expect(&find::text("Holding"), matcher::gone());
    t.finish();
}

/// A tester with no agent replaces its root as one with an agent does, and the frame it presents
/// is the frame's report: one rebuild of the same type keeps the state and builds the new label,
/// and one of another type disposes it.
///
/// Fails against a replacement that only an observed connection serves, or whose frame the
/// report does not keep.
#[test]
fn an_unobserved_tester_replaces_its_root() {
    let lifecycle = Rc::new(Lifecycle::default());
    let mut t = Tester::mount_unobserved(
        Counted {
            label: "First",
            lifecycle: Rc::clone(&lifecycle),
        },
        TestWindow::default(),
    );
    t.replace_root(Counted {
        label: "Second",
        lifecycle: Rc::clone(&lifecycle),
    });
    assert_eq!(*lifecycle.built.borrow(), ["First", "Second"]);
    assert_eq!(lifecycle.created.get(), 1, "the mounted state is kept");
    let first = t.frame().report().build.elements_built;
    assert!(first > 0, "the report is the replacement's frame");
    t.replace_root(Counted {
        label: "Third",
        lifecycle: Rc::clone(&lifecycle),
    });
    assert_eq!(
        t.frame().report().build.elements_built,
        first,
        "each replacement reports its own frame alone"
    );
    t.replace_root(SizedBox::new(10.0, 10.0));
    assert_eq!(
        lifecycle.disposed.get(),
        1,
        "another type disposes the state"
    );
    assert_eq!(
        lifecycle.built.borrow().len(),
        3,
        "and builds no more of it"
    );
    t.finish();
}

/// Holds the sentinel it was made with as a field of the view itself, not of a state.
#[derive(Clone, StatelessView)]
struct HoldsInView {
    _held: Rc<DropSentinel>,
}

impl StatelessView for HoldsInView {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("Held")
    }
}

/// The end lets go of the view under test before it reads the ledger, though the tester keeps
/// that view where it could replace it: a sentinel the view itself holds, not its state, is
/// dropped by then, on either depth.
///
/// Fails against an end that keeps the view under test until the tester drops.
#[test]
fn the_end_lets_go_of_the_view_it_could_replace() {
    for observed in [true, false] {
        let result = if observed {
            let mut t = Tester::mount(SizedBox::shrink());
            let held = Rc::new(t.ledger().plant());
            t.replace_root(HoldsInView { _held: held });
            t.try_finish()
        } else {
            let mut t = Tester::mount_unobserved(SizedBox::shrink(), TestWindow::default());
            let held = Rc::new(t.ledger().plant());
            t.replace_root(HoldsInView { _held: held });
            t.try_finish()
        };
        assert!(result.is_ok(), "observed: {observed}: {result:?}");
    }
}

/// A panic in the frame that replaces the root unwinds out of the step that raises it, and
/// poisons the tester: its `Drop` checks nothing and names the step. The drop of the state the
/// replacement replaces unwinds out of `replace_root` as a pump's does; the replacement's paint
/// panic presents its frame (ADR-0478), and the step after `replace_root` raises it.
///
/// Fails against a replacement that contains the frame's panic, or that runs outside the step's
/// guard.
#[test]
fn a_panic_in_the_replacing_frame_is_the_failure_and_poisons_the_tester() {
    type Root = fn() -> BoxedView;
    type Step = fn(&mut Tester<Headless>, BoxedView);
    let rows: [(&str, Root, Root, Step, &str, &str); 2] = [
        (
            "the replacement's paint",
            || Text::new("Shown").into_view().boxed(),
            || {
                CustomPaint::new()
                    .painter(FailingPaint(true))
                    .size(Size::new(20.0, 20.0))
                    .into_view()
                    .boxed()
            },
            |t, view| {
                t.replace_root(view);
                t.pump();
            },
            "panicked in paint",
            "pump",
        ),
        (
            "the drop of the replaced state",
            || PanicsOnDispose.into_view().boxed(),
            || Text::new("Shown").into_view().boxed(),
            |t, view| t.replace_root(view),
            "a drop failed",
            "replace_root",
        ),
    ];
    for (row, mounted, replacement, step, failure, step_name) in rows {
        let ((), log) = capture(|| {
            let mut t = Tester::mount(mounted());
            let caught = flui_foundation::panic::catch(|| step(&mut t, replacement()));
            let payload = caught.expect_err("the replacing frame panics");
            let message = payload.text().unwrap_or_default().to_owned();
            assert!(
                message.contains(failure),
                "{row}: the application's panic is the failure: {message}"
            );
            drop(t);
        });
        let skipped = skipped_because(&log).expect("the end says its checks did not run");
        assert!(
            skipped.contains("poisoned") && skipped.contains(step_name),
            "{row}: the reason names the poison and the step: {skipped}"
        );
    }
}

/// The high-contrast preference and the motion policy a build read from `MediaQuery`.
type MediaQueryRead = (Option<bool>, Option<flui_animation::MotionPolicy>);

/// Records the high-contrast preference and the motion policy `MediaQuery` hands it, one pair per
/// build.
#[derive(Clone, StatelessView)]
struct ReadsMediaQuery {
    reads: MediaQueryReads,
}

impl StatelessView for ReadsMediaQuery {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let read = (
            flui_view::environment::MediaQuery::high_contrast_of(ctx),
            flui_view::environment::MediaQuery::motion_of(ctx),
        );
        self.reads.borrow_mut().push(read);
        SizedBox::new(10.0, 10.0)
    }
}

/// What the `MediaQuery` reader of the platform tests has built, newest last.
type MediaQueryReads = Rc<RefCell<Vec<MediaQueryRead>>>;

/// Reports high contrast, pumps, and reports a revision without it, checking that the reader
/// builds each at the next pump and not at the write.
fn report_high_contrast<S>(t: &mut Tester<Headless<S>>, reads: &MediaQueryReads)
where
    Headless<S>: Target,
{
    use flui_platform::SystemPreferences;

    let high_contrast = || reads.borrow().last().expect("the reader built").0;
    assert_eq!(high_contrast(), Some(false), "the platform reports none");
    let built = reads.borrow().len();
    t.platform()
        .set_system_preferences(SystemPreferences::default().with_high_contrast(true));
    assert_eq!(reads.borrow().len(), built, "the write runs no frame");
    t.pump();
    assert_eq!(high_contrast(), Some(true), "the next pump builds it");
    t.platform()
        .set_system_preferences(SystemPreferences::default());
    t.pump();
    assert_eq!(
        high_contrast(),
        Some(false),
        "a later revision withdraws it"
    );
}

/// A system preference the test reports through the platform reaches a `MediaQuery` reader at
/// the next pump and not before, with and without an agent; a revision without it withdraws it.
///
/// Fails against a write that drops the revision, and against one that pumps.
#[test]
fn a_reported_system_preference_reaches_a_reader_at_the_next_pump() {
    let reads = MediaQueryReads::default();
    let view = ReadsMediaQuery {
        reads: Rc::clone(&reads),
    };
    let mut t = Tester::mount(view.clone());
    report_high_contrast(&mut t, &reads);
    t.finish();

    reads.borrow_mut().clear();
    let mut t = Tester::mount_unobserved(view, TestWindow::default());
    report_high_contrast(&mut t, &reads);
    t.finish();
}

/// Applies `Reduce` under full platform motion, `Full` under reduced platform motion, then
/// follows the platform again, checking that the reader builds each at the next pump.
fn apply_motion_policies<S>(t: &mut Tester<Headless<S>>, reads: &MediaQueryReads)
where
    Headless<S>: Target,
{
    use flui_animation::{MotionOverride, MotionPolicy};
    use flui_platform::{MotionPreference, SystemPreferences};

    let motion = || reads.borrow().last().expect("the reader built").1;
    assert_eq!(motion(), Some(MotionPolicy::Full));
    let built = reads.borrow().len();
    t.platform().set_motion(MotionOverride::Reduce);
    assert_eq!(reads.borrow().len(), built, "the write runs no frame");
    t.pump();
    assert_eq!(
        motion(),
        Some(MotionPolicy::Reduce),
        "Reduce over full motion"
    );
    t.platform()
        .set_system_preferences(SystemPreferences::default().with_motion(MotionPreference::Reduce))
        .set_motion(MotionOverride::Full);
    t.pump();
    assert_eq!(
        motion(),
        Some(MotionPolicy::Full),
        "Full over reduced motion"
    );
    t.platform().set_motion(MotionOverride::FollowSystem);
    t.pump();
    assert_eq!(
        motion(),
        Some(MotionPolicy::Reduce),
        "following the platform again reduces"
    );
}

/// The motion policy the test applies reaches a `MediaQuery` reader at the next pump, over the
/// motion preference the platform reports, with and without an agent: `Reduce` reduces under a
/// platform that asks for full motion, and `Full` restores it under one that asks for less.
///
/// Fails against a write that leaves the policy as it was, and against one that pumps.
#[test]
fn an_applied_motion_policy_reaches_a_reader_at_the_next_pump() {
    let reads = MediaQueryReads::default();
    let view = ReadsMediaQuery {
        reads: Rc::clone(&reads),
    };
    let mut t = Tester::mount(view.clone());
    apply_motion_policies(&mut t, &reads);
    t.finish();

    reads.borrow_mut().clear();
    let mut t = Tester::mount_unobserved(view, TestWindow::default());
    apply_motion_policies(&mut t, &reads);
    t.finish();
}

/// A move of the clock by zero is a frame: an animation started before it counts from there, so
/// the time moved after it is the animation's own.
///
/// Fails where a move by zero runs nothing: the run then starts at the first frame that follows,
/// and is a frame behind.
#[test]
fn a_move_by_zero_is_a_frame_an_animation_counts_from() {
    use flui_animation::Animation as _;

    let mut t = Tester::mount(SizedBox::new(10.0, 10.0));
    let owner = AnimationController::builder(Duration::from_millis(100))
        .build_on(Some(&t.platform().animation_registry()));
    let controller = owner.controller();
    controller.forward().expect("a fresh controller forwards");
    t.pump_for(Duration::ZERO);
    assert_eq!(controller.value(), 0.0, "the run starts here");
    t.pump_for(Duration::from_millis(50));
    assert!(
        (controller.value() - 0.5).abs() < 1e-9,
        "half of the run has passed: {}",
        controller.value()
    );
    t.finish();
}

/// Records every lifecycle state its window's lifecycle reports after the mount.
#[derive(Clone, StatefulView)]
struct HearsLifecycle {
    heard: Rc<RefCell<Vec<flui_view::AppLifecycleState>>>,
}

/// Born subscribed: the subscription lives as long as the state.
struct HearsLifecycleState {
    _subscription: flui_view::LifecycleSubscription,
}

impl StatefulView for HearsLifecycle {
    type State = HearsLifecycleState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let heard = Rc::clone(&self.heard);
        let (_initial, subscription) = ctx
            .lifecycle_handle()
            .expect("a mounted window has a lifecycle")
            .subscribe(move |state| heard.borrow_mut().push(state))
            .expect("the window is open");
        HearsLifecycleState {
            _subscription: subscription,
        }
    }
}

impl ViewState<HearsLifecycle> for HearsLifecycleState {
    fn build(&self, _view: &HearsLifecycle, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// One report of the window a lifecycle test makes through the platform.
#[derive(Clone, Copy)]
enum WindowReport {
    Focused(bool),
    Visible(bool),
}

/// Reports the window unfocused, hidden, shown and focused again, in that order, checking after
/// each write what `heard` holds, and after a pump that the frame adds nothing to it.
fn report_focus_and_visibility<S>(
    t: &mut Tester<Headless<S>>,
    heard: &RefCell<Vec<flui_view::AppLifecycleState>>,
) where
    Headless<S>: Target,
{
    use flui_view::AppLifecycleState::{Hidden, Inactive, Resumed};

    let rows = [
        ("unfocused", WindowReport::Focused(false), Inactive),
        ("hidden", WindowReport::Visible(false), Hidden),
        ("shown", WindowReport::Visible(true), Inactive),
        ("focused", WindowReport::Focused(true), Resumed),
    ];
    for (count, (case, report, state)) in rows.into_iter().enumerate() {
        match report {
            WindowReport::Focused(focused) => {
                t.platform().set_window_focused(focused);
            }
            WindowReport::Visible(visible) => {
                t.platform().set_window_visible(visible);
            }
        }
        assert_eq!(
            heard.borrow().len(),
            count + 1,
            "{case}: heard at the write"
        );
        assert_eq!(heard.borrow().last(), Some(&state), "{case}");
        t.pump();
        assert_eq!(
            heard.borrow().len(),
            count + 1,
            "{case}: the frame reports no more"
        );
    }
}

/// The window's focus and visibility the test reports through the platform reach a lifecycle
/// listener as the write runs, as a backend's callbacks do, on either depth: losing the focus
/// makes the window inactive, hiding it hidden, showing it inactive again and focusing it
/// resumes it.
///
/// Fails against a write of either that the host does not deliver, or that reports the other.
#[test]
fn reported_focus_and_visibility_reach_a_lifecycle_listener() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let view = HearsLifecycle {
        heard: Rc::clone(&heard),
    };
    let mut t = Tester::mount(view.clone());
    report_focus_and_visibility(&mut t, &heard);
    t.finish();

    heard.borrow_mut().clear();
    let mut t = Tester::mount_unobserved(view, TestWindow::default());
    report_focus_and_visibility(&mut t, &heard);
    t.finish();
}

/// Panics in the lifecycle listener it subscribes, at the first state reported after the mount.
#[derive(Clone, StatefulView)]
struct PanicsOnLifecycle;

/// Born subscribed: the subscription lives as long as the state.
struct PanicsOnLifecycleState {
    _subscription: flui_view::LifecycleSubscription,
}

impl StatefulView for PanicsOnLifecycle {
    type State = PanicsOnLifecycleState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let (_initial, subscription) = ctx
            .lifecycle_handle()
            .expect("a mounted window has a lifecycle")
            .subscribe(|state| panic!("a lifecycle listener failed at {state:?}"))
            .expect("the window is open");
        PanicsOnLifecycleState {
            _subscription: subscription,
        }
    }
}

impl ViewState<PanicsOnLifecycle> for PanicsOnLifecycleState {
    fn build(&self, _view: &PanicsOnLifecycle, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// A lifecycle listener that panics inside a focus write unwinds out of the write, and poisons
/// the tester: its `Drop` checks nothing and names the step.
///
/// Fails against a write that contains the listener's panic, or that runs outside the step's
/// guard.
#[test]
fn a_panic_in_a_platform_write_is_the_failure_and_poisons_the_tester() {
    let ((), log) = capture(|| {
        let mut t = Tester::mount(PanicsOnLifecycle);
        let caught = flui_foundation::panic::catch(|| {
            t.platform().set_window_focused(false);
        });
        let payload = caught.expect_err("the listener panics inside the write");
        let message = payload.text().unwrap_or_default().to_owned();
        assert!(
            message.contains("a lifecycle listener failed"),
            "the listener's panic is the failure: {message}"
        );
        drop(t);
    });
    let skipped = skipped_because(&log).expect("the end says its checks did not run");
    assert!(
        skipped.contains("poisoned") && skipped.contains("platform.set_window_focused"),
        "the reason names the poison and the step: {skipped}"
    );
}

/// A write to the platform after the test's connection ended fails as every step then does,
/// naming the end and the step, and poisons the tester: its `Drop` checks nothing and says why.
///
/// Fails against a write that reaches a retired host, or that fails without naming its step.
#[test]
fn a_platform_write_after_the_end_fails_and_names_the_step() {
    type Write = fn(&mut Tester);
    let rows: [(&str, Write); 4] = [
        ("platform.set_system_preferences", |t| {
            t.platform()
                .set_system_preferences(flui_platform::SystemPreferences::default());
        }),
        ("platform.set_motion", |t| {
            t.platform()
                .set_motion(flui_animation::MotionOverride::Reduce);
        }),
        ("platform.set_window_focused", |t| {
            t.platform().set_window_focused(false);
        }),
        ("platform.set_window_visible", |t| {
            t.platform().set_window_visible(false);
        }),
    ];
    for (verb, write) in rows {
        let ((), log) = capture(|| {
            let mut t = Tester::mount(SizedBox::shrink());
            let unpassed = t
                .connection_mut()
                .finish(&flui_protocol::client::EndChecks::default());
            assert!(unpassed.is_empty(), "{verb}: {unpassed:?}");
            let caught = flui_foundation::panic::catch(|| write(&mut t));
            let payload = caught.expect_err("a write after the end fails");
            let message = payload.text().unwrap_or_default().to_owned();
            assert!(
                message.contains("the test has ended") && message.contains(verb),
                "{verb}: the failure names the end and the step: {message}"
            );
            drop(t);
        });
        let skipped = skipped_because(&log).expect("the end says its checks did not run");
        assert!(
            skipped.contains("poisoned") && skipped.contains("the test has ended"),
            "{verb}: the reason names the poison and the end: {skipped}"
        );
    }
}

/// A read reports a heading's level, the selection of a node of no selection role, and the
/// context menu a node offers, which a semantics action opens through the window's agent.
///
/// Fails against a read that drops the level, one that reports `selected` only on a selection
/// item, one that lists no `show_context_menu`, and an agent that does not route it.
#[test]
fn a_read_reports_a_heading_level_a_selection_of_any_role_and_the_context_menu() {
    use flui_protocol::wire::{ActionName, Role};
    use flui_widgets::Semantics;
    use flui_widgets::prelude::{HeadingLevel, SemanticsRole};
    use std::cell::Cell;

    let opened = Rc::new(Cell::new(0_u32));
    let menu = Rc::clone(&opened);
    let mut t = Tester::mount(flui_widgets::Column::new((
        Semantics::new()
            .heading_level(HeadingLevel::H2)
            .label("Settings")
            .child(SizedBox::new(80.0, 20.0)),
        Semantics::new()
            .label("Home")
            .selected(true)
            .child(SizedBox::new(80.0, 20.0)),
        Semantics::new()
            .role(SemanticsRole::Button)
            .label("Menu")
            .on_show_context_menu(move |_ctx| menu.set(menu.get() + 1))
            .child(SizedBox::new(80.0, 20.0)),
    )));

    let heading = t.read(&find::role(Role::Heading));
    assert_eq!(
        (heading.name.as_deref(), heading.level),
        (Some("Settings"), Some(2)),
        "{heading:?}"
    );
    let home = t.read(&find::text("Home"));
    assert_eq!(
        (home.role, home.selected),
        (Role::Label, Some(true)),
        "{home:?}"
    );
    let button = t.read(&find::button("Menu"));
    assert_eq!(button.level, None, "{button:?}");
    assert!(
        button.actions.contains(&ActionName::ShowContextMenu),
        "{button:?}"
    );

    t.semantics_action(&find::button("Menu"), ActionName::ShowContextMenu);
    assert_eq!(opened.get(), 1, "the context-menu handler ran once");
    t.finish();
}

/// A window hidden at the end runs no frame to assemble its semantics, and its end passes:
/// the semantics tree of a runtime that runs no frames is not counted.
#[test]
fn a_window_hidden_at_the_end_passes_it() {
    let mut t = Tester::mount(Text::new("Shown"));
    t.platform().set_window_visible(false);
    t.pump();
    t.finish();
}

/// A button of `width` by `height` named `label`, whose click counts into `clicks`.
fn counting_button(
    label: &str,
    (width, height): (f64, f64),
    clicks: &Rc<std::cell::Cell<u32>>,
) -> flui_widgets::Semantics {
    use flui_widgets::Semantics;
    use flui_widgets::prelude::SemanticsRole;

    let clicks = Rc::clone(clicks);
    Semantics::new()
        .role(SemanticsRole::Button)
        .label(label)
        .on_focus(|_ctx| {})
        .on_click(move |_ctx| clicks.set(clicks.get() + 1))
        .child(SizedBox::new(width, height))
}

/// A semantics action asked of an element reaches the handler its semantics published, with no
/// pointer and no key, and a value reaches a `set_value` handler with its argument; an action
/// the element does not offer is refused by the window, with nothing run.
///
/// Fails if the verb sends a pointer tap in place of the action (the handlers here take no
/// pointer), drops the value, or answers an action nobody offers as done.
#[test]
fn a_semantics_action_reaches_the_handler_an_element_published() {
    use flui_protocol::wire::{ActionName, Role};
    use flui_widgets::Semantics;
    use flui_widgets::prelude::SemanticsRole;
    use std::cell::Cell;

    let clicks = Rc::new(Cell::new(0_u32));
    let typed = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = Rc::clone(&typed);
    let mut t = Tester::mount(flui_widgets::Column::new((
        counting_button("Save", (80.0, 48.0), &clicks),
        Semantics::new()
            .role(SemanticsRole::TextInput)
            .label("Name")
            .on_focus(|_ctx| {})
            .on_set_value(move |_ctx, value: &str| sink.borrow_mut().push(value.to_owned()))
            .child(SizedBox::new(80.0, 48.0)),
    )));

    t.semantics_action(&find::button("Save"), ActionName::Invoke);
    assert_eq!(clicks.get(), 1, "the click handler ran once");
    t.set_value(&find::role(Role::TextInput), "Ada");
    assert_eq!(*typed.borrow(), ["Ada"], "the value reached its handler");

    let refused = t
        .try_semantics_action(&find::button("Save"), ActionName::Expand)
        .expect_err("a button offers no expand");
    assert!(
        matches!(refused, TestError::Agent { .. }),
        "the window refuses an action the element does not offer: {refused}"
    );
    assert_eq!(
        refused.diagnosis().verb,
        "semantics_action",
        "the failure is the verb's step"
    );
    drop(refused);
    let unset = t
        .try_set_value(&find::button("Save"), "Ada")
        .expect_err("a button takes no value");
    assert!(
        matches!(unset, TestError::Agent { .. }),
        "the window refuses a value the element does not take: {unset}"
    );
    assert_eq!(
        unset.diagnosis().verb,
        "set_value",
        "the failure is the verb's step"
    );
    drop(unset);
    assert_eq!(clicks.get(), 1, "a refused action runs nothing");
    t.finish();
}

/// A command asked of an element by its label reaches its own handler, and one the element does not offer is
/// refused by the window with nothing run.
#[test]
fn a_command_reaches_the_handler_of_its_label() {
    let done = Rc::new(RefCell::new(Vec::<&str>::new()));
    let does = |what: &'static str| {
        let done = Rc::clone(&done);
        move |_: &mut flui_view::EventContext<'_>| done.borrow_mut().push(what)
    };
    let mut t = Tester::mount(
        flui_widgets::Semantics::new()
            .label("Alice")
            .custom_action("Archive Alice", does("archive"))
            .custom_action("Pin Alice", does("pin"))
            .child(SizedBox::new(80.0, 48.0)),
    );

    t.command(&find::text("Alice"), "Pin Alice");
    assert_eq!(*done.borrow(), ["pin"]);
    let refused = t
        .try_command(&find::text("Alice"), "Archive Bob")
        .expect_err("Alice's row is not Bob's");
    assert!(matches!(refused, TestError::Agent { .. }), "{refused}");
    assert_eq!(refused.diagnosis().verb, "command");
    drop(refused);
    assert_eq!(done.borrow().len(), 1, "a refused command runs nothing");
    t.finish();
}

/// A row that comes a while after its window, as one read from a disk does, and what was done to it.
#[derive(Clone, StatefulView)]
struct Late {
    after: Duration,
    done: Rc<Cell<u32>>,
}

struct LateState {
    has_come: Signal<bool>,
    _read: Option<flui_scheduler::TaskToken>,
}

impl StatefulView for Late {
    type State = LateState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let has_come = ctx.signal(false);
        let read = ctx
            .timer()
            .expect("the window has a timer")
            .sleep(self.after);
        let driver = ctx.async_driver().expect("the window runs tasks");
        let source = ctx.writer_source();
        LateState {
            has_come,
            _read: Some(driver.spawn_local(Box::pin(async move {
                read.await;
                source
                    .write(|ctx| has_come.set(ctx, true))
                    .expect("the signal lives");
            }))),
        }
    }
}

impl ViewState<Late> for LateState {
    fn build(&self, view: &Late, ctx: &dyn BuildContext) -> impl IntoView {
        let done = Rc::clone(&view.done);
        if !self.has_come.get(ctx) {
            return SizedBox::shrink().into_view().boxed();
        }
        flui_widgets::Semantics::new()
            .label("Alice")
            .custom_action("Archive Alice", move |_| done.set(done.get() + 1))
            .child(SizedBox::new(80.0, 48.0))
            .into_view()
            .boxed()
    }
}

/// What an assistive technology asks of an element is asked once the element is there, as a tap is given, and
/// for no longer than the act is given.
///
/// Red-check: the action is given no time to wait.
///
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_gesture.rs
/// -        options.timeout_ms = params.timeout_ms;
/// +        options.timeout_ms = Some(0);
/// ```
#[test]
fn a_command_waits_for_its_element() {
    let done = Rc::new(Cell::new(0));
    let mut t = Tester::mount(Late {
        after: Duration::from_millis(500),
        done: Rc::clone(&done),
    });
    let alice = find::text("Alice");

    let short = GestureOptions::default().timeout_ms(100);
    let early = t.with(short).try_command(&alice, "Archive Alice");
    let early = early.expect_err("it has not come yet");
    assert!(matches!(early, TestError::NotFound { .. }), "{early}");
    let waited = t.connection().now().time;
    let given = Duration::from_millis(100)..Duration::from_millis(400);
    assert!(given.contains(&waited), "{waited:?}");
    let short = || GestureOptions::default().timeout_ms(50);
    let set = t.with(short()).try_set_value(&alice, "Bob");
    let invoke = flui_protocol::wire::ActionName::Invoke;
    let asked = t.with(short()).try_semantics_action(&alice, invoke);
    for missed in [set, asked] {
        let missed = missed.expect_err("it has not come yet");
        assert!(matches!(missed, TestError::NotFound { .. }), "{missed}");
    }
    let waited = t.connection().now().time;
    assert!(given.contains(&waited), "{waited:?}");

    t.command(&alice, "Archive Alice");
    assert_eq!(done.get(), 1);
    t.finish();
}

/// An element that offers what is asked of it and does nothing fails the step: a test that goes on would look
/// for a change nothing made.
#[test]
fn an_element_that_did_nothing_fails_the_step() {
    use flui_protocol::wire::{ActionName, Role};
    use flui_widgets::{ActionOutcome, Semantics, prelude::SemanticsRole};

    let mut t = Tester::mount(flui_widgets::Column::new((
        Semantics::new()
            .label("Alice")
            .on_click(|_| ActionOutcome::NotPerformed)
            .on_scroll_into_view(|_, _| ActionOutcome::NotPerformed)
            .custom_action("Archive Alice", |_| ActionOutcome::NotPerformed)
            .child(SizedBox::new(80.0, 48.0)),
        Semantics::new()
            .role(SemanticsRole::TextInput)
            .label("Name")
            .on_set_value(|_, _: &str| ActionOutcome::NotPerformed)
            .child(SizedBox::new(80.0, 48.0)),
    )));
    let alice = find::text("Alice");
    let steps: [(&str, Result<(), TestError>); 4] = [
        ("command", t.try_command(&alice, "Archive Alice")),
        (
            "set_value",
            t.try_set_value(&find::role(Role::TextInput), "Bob"),
        ),
        (
            "semantics_action",
            t.try_semantics_action(&alice, ActionName::Invoke),
        ),
        ("scroll_into_view", t.try_scroll_into_view(&alice)),
    ];
    for (verb, step) in steps {
        let declined = step.expect_err("nothing was done");
        assert!(matches!(declined, TestError::Declined { .. }), "{declined}");
        assert_eq!(declined.diagnosis().verb, verb);
    }
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

/// An error names what it is about as a person writes it, and never as its fields.
#[test]
fn an_error_says_in_words_what_it_was_about() {
    use flui_protocol::wire::ActionName;
    use flui_widgets::{ActionOutcome, Semantics};

    let mut t = Tester::mount(
        Semantics::new()
            .label("Alice")
            .on_click(|_| ActionOutcome::NotPerformed)
            .child(SizedBox::new(80.0, 48.0)),
    );
    let alice = find::text("Alice");
    let errors = [
        t.try_semantics_action(&alice, ActionName::Invoke)
            .expect_err("nothing was done"),
        t.try_expect(&alice, matcher::value("Bob"))
            .expect_err("it has no value"),
    ];
    let starts = [
        "element \"Alice\" offers it and did not do it when asked",
        "expected element \"Alice\" matches 1 element and element \"Alice\" has value \"Bob\": ",
    ];
    for (error, start) in errors.into_iter().zip(starts) {
        let said = error.to_string();
        assert!(said.starts_with(start), "{said}");
        assert!(!said.contains("Locator {"), "{said}");
    }
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

/// An audit in the middle of a test judges the frame shown by the rules it names: a named
/// button of the minimum size passes and the report lists the rules that ran; a target under
/// the minimum size is a finding of its rule, carried by the error with the whole report; a
/// rule the window does not run keeps the audit from passing, as an empty list does, which asks
/// every rule the protocol names; and a settled frame audits alike, by both of its forms.
///
/// Fails if the verb passes an audit with a finding or with a rule that did not run, drops the
/// report from its error, audits by other rules than the ones named, or takes an empty list for
/// the rules the window runs.
#[test]
fn an_audit_passes_only_a_frame_every_named_rule_ran_on_and_found_nothing_in() {
    use flui_protocol::audit::AuditRule;
    use flui_protocol::verdict::Verdict;
    use std::cell::Cell;

    let clicks = Rc::new(Cell::new(0_u32));
    let judged = [AuditRule::Unnamed, AuditRule::TargetSize];
    let mut t = Tester::mount(Center::new().child(counting_button("Save", (80.0, 48.0), &clicks)));
    let passed = t.audit(&judged);
    assert_eq!(
        (passed.verdict, passed.checked.as_slice()),
        (Verdict::Pass, judged.as_slice()),
        "{passed:?}"
    );
    assert_eq!(
        t.settle().audit(&judged).verdict,
        Verdict::Pass,
        "the settled frame audits as the tester does"
    );

    let every = t.audit(&[]);
    assert_eq!(
        (every.verdict, every.checked.as_slice()),
        (Verdict::Pass, AuditRule::ALL),
        "an empty list asks for every rule the protocol names: {every:?}"
    );

    t.replace_root(Center::new().child(text_of_a_disabled_control()));
    t.pump();
    let held = t
        .settle()
        .try_audit(&[AuditRule::Unnamed, AuditRule::TextContrast])
        .expect_err("a rule that judges nothing fails the settled frame's audit too");
    assert!(
        matches!(held, TestError::AuditFailed { .. }),
        "the settled frame's audit fails as the tester's does: {held}"
    );
    drop(held);
    let unverified = t
        .try_audit(&[AuditRule::Unnamed, AuditRule::TextContrast])
        .expect_err("a rule that judges nothing is never a pass");
    let TestError::AuditFailed { report, .. } = &unverified else {
        panic!("an audit that cannot verify fails as an audit: {unverified}");
    };
    assert_eq!(report.verdict, Verdict::CannotVerify, "{report:?}");
    assert_eq!(
        report
            .not_checked
            .iter()
            .map(|skipped| skipped.rule)
            .collect::<Vec<AuditRule>>(),
        [AuditRule::TextContrast],
        "{report:?}"
    );
    assert!(
        unverified
            .to_string()
            .contains("`text_contrast` did not run"),
        "the failure names the rule that did not run: {unverified}"
    );
    assert_eq!(
        unverified.diagnosis().verb,
        "audit",
        "the failure is the verb's step"
    );
    drop(unverified);

    t.replace_root(Center::new().child(counting_button("Save", (20.0, 12.0), &clicks)));
    t.pump();
    let small = t
        .try_audit(&judged)
        .expect_err("a 20 by 12 target is under the minimum");
    let TestError::AuditFailed { report, .. } = &small else {
        panic!("a finding fails the audit: {small}");
    };
    assert_eq!(report.verdict, Verdict::Fail, "{report:?}");
    assert_eq!(
        report
            .findings
            .iter()
            .map(|finding| finding.rule)
            .collect::<Vec<AuditRule>>(),
        [AuditRule::TargetSize],
        "{report:?}"
    );
    assert!(
        small.to_string().contains("target_size at "),
        "the failure lists each finding with its element: {small}"
    );
    assert!(
        !small.to_string().contains("not listed"),
        "a report that lists every finding counts none past it: {small}"
    );
    drop(small);
    t.finish();
}

/// A text no rule of contrast judges: its control is disabled.
fn text_of_a_disabled_control() -> flui_widgets::Semantics {
    use flui_widgets::prelude::SemanticsRole;
    use flui_widgets::{Semantics, Text};

    Semantics::new()
        .role(SemanticsRole::Button)
        .enabled(false)
        .child(Text::new("Send"))
}

/// `count` named buttons of 10 by 10, ten a row: each a target under the minimum size.
fn small_targets(count: usize, clicks: &Rc<std::cell::Cell<u32>>) -> flui_widgets::Column {
    use flui_view::BoxedView;
    use flui_widgets::{Column, Row};

    let labels = (0..count)
        .map(|index| format!("Target {index}"))
        .collect::<Vec<String>>();
    Column::new(
        labels
            .chunks(10)
            .map(|row| {
                Row::new(
                    row.iter()
                        .map(|label| {
                            counting_button(label, (10.0, 10.0), clicks)
                                .into_view()
                                .boxed()
                        })
                        .collect::<Vec<BoxedView>>(),
                )
                .into_view()
                .boxed()
            })
            .collect::<Vec<BoxedView>>(),
    )
}

/// A sink that takes a number of bytes and refuses the rest.
struct Bounded(usize);

impl std::fmt::Write for Bounded {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0 = self.0.checked_sub(text.len()).ok_or(std::fmt::Error)?;
        Ok(())
    }
}

/// An audit's failure says how many findings its report lists and how many it counts past
/// them, one more than the report holds included, then each rule that did not run; written to
/// a sink that refuses part of it, the message ends there with the sink's refusal.
///
/// Fails if the message drops the count of the findings a report does not list, counts none
/// when one is left, or panics where its sink refuses.
#[test]
fn an_audit_failure_counts_the_findings_its_report_does_not_list() {
    use flui_protocol::audit::{AuditReport, AuditRule};
    use std::cell::Cell;
    use std::fmt::Write as _;

    let clicks = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount(flui_widgets::Column::new((
        small_targets(AuditReport::MAX_FINDINGS + 1, &clicks),
        text_of_a_disabled_control(),
    )));
    let failed = t
        .try_audit(&[AuditRule::TargetSize, AuditRule::TextContrast])
        .expect_err("every target is under the minimum");
    let TestError::AuditFailed { report, .. } = &failed else {
        panic!("a finding fails the audit: {failed}");
    };
    assert_eq!(
        (report.findings.len(), report.truncated),
        (AuditReport::MAX_FINDINGS, 1),
        "one finding past the most a report lists"
    );
    let message = failed.to_string();
    let headline = "256 element(s) break a rule and 1 more not listed\n`text_contrast` did not run";
    let Some(starts) = message.find(headline) else {
        panic!(
            "the failure counts what it lists, what it does not and the rule not run: {message}"
        );
    };
    for room in 0..starts + headline.len() {
        let written = flui_foundation::panic::catch(|| write!(Bounded(room), "{failed}"));
        assert!(
            matches!(written, Ok(Err(std::fmt::Error))),
            "a sink with room for {room} bytes refuses the rest, and the message says so"
        );
    }
    drop(failed);
    t.finish();
}

/// The verbs that ask a semantics action raise a refusal as every verb does, and an audit of a
/// test that has ended fails as an error its `try_` form returns.
///
/// Fails against a verb that returns from a refusal as if the action ran, and against an audit
/// that panics where its `try_` form names a failure.
#[test]
fn a_refused_semantics_action_raises_and_an_audit_after_the_end_is_an_error() {
    use flui_protocol::wire::ActionName;
    use std::cell::Cell;

    type Ask = fn(&mut Tester);
    let rows: [(&str, Ask); 2] = [
        ("semantics_action", |t| {
            t.semantics_action(&find::button("Save"), ActionName::Expand);
        }),
        ("set_value", |t| t.set_value(&find::button("Save"), "Ada")),
    ];
    for (verb, ask) in rows {
        let clicks = Rc::new(Cell::new(0_u32));
        let mut t = Tester::mount(counting_button("Save", (80.0, 48.0), &clicks));
        let caught = flui_foundation::panic::catch(|| ask(&mut t));
        let payload = caught.expect_err("a button offers neither");
        let message = payload.text().unwrap_or_default().to_owned();
        assert!(
            message.contains("the window answered"),
            "{verb}: the refusal is the failure: {message}"
        );
        assert_eq!(clicks.get(), 0, "{verb}: a refused action runs nothing");
    }

    let clicks = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount(counting_button("Save", (80.0, 48.0), &clicks));
    let unpassed = t
        .connection_mut()
        .finish(&flui_protocol::client::EndChecks::default());
    assert!(unpassed.is_empty(), "{unpassed:?}");
    let ended = t.try_audit(&[]).expect_err("the test has ended");
    assert!(
        matches!(ended, TestError::Agent { .. })
            && ended.to_string().contains("the test has ended"),
        "an audit after the end fails as every step then does: {ended}"
    );
}

/// Two that match are one too many for a find that names one, and enough for a find of all.
#[test]
fn several_that_match_exist_only_for_a_find_of_all() {
    let row = || Text::new("Row").into_view().boxed();
    let mut t = Tester::mount(Column::new(vec![row(), row()]));
    t.expect(&find::text("Row").all(), matcher::exists());
    t.expect(&find::text("Row").all(), matcher::count(2));
    let one = t.try_expect(&find::text("Row"), matcher::exists());
    assert!(matches!(one, Err(TestError::Unsatisfied { .. })), "{one:?}");
    t.finish();
}

/// A leaf that takes its name from a cell each time it is described, and marks nothing when the
/// cell changes: the defect a cell shared between a view and its render object leaves.
struct NamedByCell(Rc<Cell<&'static str>>);

impl flui_foundation::inspect::Inspect for NamedByCell {
    fn kind(&self) -> &'static str {
        "NamedByCell"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for NamedByCell {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(40.0, 40.0)))
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        config.set_semantics_boundary(true);
        config.set_label(self.0.get());
    }
}

#[derive(Clone)]
struct CellName(Rc<Cell<&'static str>>);

impl flui_view::RenderView for CellName {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = NamedByCell;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> NamedByCell {
        NamedByCell(Rc::clone(&self.0))
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut NamedByCell,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl flui_view::View for CellName {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// What a screen reader was told is held to the render tree at a test's end (ADR-0400 §7): a name
/// that changed and marked nothing runs no pass, so no frame and no lookup of the test shows it. An
/// end that asks for no check reads nothing.
///
/// Fails if the end stops reading what the window published, or reads it unasked.
#[test]
fn a_name_nobody_published_fails_the_end() {
    let renamed = || {
        let name = Rc::new(Cell::new("before"));
        let mut t = Tester::mount(CellName(Rc::clone(&name)));
        t.expect(&find::text("before"), matcher::exists());
        name.set("after");
        t
    };
    let report = renamed()
        .try_finish()
        .expect_err("the window still says the old name");
    assert_eq!(report_checks(&report), ["semantics"], "{report}");
    let said = report.to_string();
    assert!(
        said.contains("before") && said.contains("after"),
        "both names are told: {said}"
    );

    let mut unread = renamed();
    let connection = unread.connection_mut();
    assert_eq!(connection.finish(&EndChecks::none()), []);
}

#[test]
fn press_keys_presses_each_chord_in_turn_and_releases_it_in_reverse() {
    let (mut t, log) = key_log();
    t.press_keys(&["Control+a", "Enter", "Shift++"]);
    assert_eq!(
        *log.borrow(),
        [
            "down Control^",
            "down a^",
            "up a^",
            "up Control",
            "down Enter",
            "up Enter",
            "down Shift^",
            "down +^",
            "up +^",
            "up Shift",
        ]
    );
    t.finish();
}

/// A chord is read as the protocol reads it: one that does not read (a `+` with no key after it,
/// a key after a `+` key with no `+` between, a key name with space around it, no key at all) is
/// refused `invalid_argument`, and nothing of the call is pressed, the chords before it included.
#[test]
fn a_chord_that_does_not_read_presses_nothing() {
    for chord in ["Control+", "Shift+", "+a", "a++b", "Control + a", ""] {
        let (mut t, log) = key_log();
        let code = match t.try_press_keys(&["Enter", chord]) {
            Err(TestError::Agent { error, .. }) => error.code,
            other => panic!("{chord:?}: {other:?}"),
        };
        assert_eq!(
            code,
            flui_protocol::error::ErrorCode::InvalidArgument,
            "{chord:?}"
        );
        assert!(log.borrow().is_empty(), "{chord:?}: {:?}", log.borrow());
        t.finish();
    }
}

/// A `+` where a key stands is the plus key, alone or after modifiers; a space is the space key.
#[test]
fn the_plus_key_and_the_space_key_are_pressed_as_keys() {
    let cases: [(&str, &[&str]); 4] = [
        ("+", &["down +", "up +"]),
        (
            "Control++",
            &["down Control^", "down +^", "up +^", "up Control"],
        ),
        (
            "Shift+Control++",
            &[
                "down Shift^",
                "down Control^^",
                "down +^^",
                "up +^^",
                "up Control^",
                "up Shift",
            ],
        ),
        (" ", &["down  ", "up  "]),
    ];
    for (chord, heard) in cases {
        let (mut t, log) = key_log();
        t.press_keys(&[chord]);
        assert_eq!(*log.borrow(), heard, "{chord:?}");
        t.finish();
    }
}

/// A `FutureBuilder` that shows "waiting" until the returned call wakes it
/// with 7.
fn pending_future() -> (Tester, impl FnOnce()) {
    use std::cell::RefCell;
    use std::task::{Context, Poll, Waker};

    use flui_widgets::{FutureBuilder, FutureFactory, SnapshotBuilder};

    let waker: Rc<RefCell<Option<Waker>>> = Rc::default();
    let ready: Rc<RefCell<bool>> = Rc::default();
    let factory: FutureFactory<u32, ()> = {
        let waker = Rc::clone(&waker);
        let ready = Rc::clone(&ready);
        Rc::new(move || {
            let waker = Rc::clone(&waker);
            let ready = Rc::clone(&ready);
            Box::pin(std::future::poll_fn(move |ctx: &mut Context<'_>| {
                if *ready.borrow() {
                    return Poll::Ready(Ok(7));
                }
                *waker.borrow_mut() = Some(ctx.waker().clone());
                Poll::Pending
            }))
        })
    };
    let builder: SnapshotBuilder<u32, ()> = Rc::new(|_ctx, snapshot| {
        let text = snapshot
            .data()
            .map_or_else(|| "waiting".to_owned(), |value| format!("got {value}"));
        Text::new(text).into_view().boxed()
    });
    let mut t = Tester::mount(FutureBuilder::keyed(Some(1_u32), factory, builder));
    t.expect(&find::text("waiting"), matcher::exists());
    let wake = move || {
        *ready.borrow_mut() = true;
        waker
            .borrow_mut()
            .take()
            .expect("the first poll stored its waker")
            .wake();
    };
    (t, wake)
}

/// A completion the test wakes between frames is polled by a frame the expectation runs before it
/// reads; the expectation reads the tree that frame committed before it calls the application idle.
#[test]
fn an_expectation_reads_the_tree_a_ready_completion_committed() {
    let (mut t, wake) = pending_future();
    wake();
    t.expect(&find::text("got 7"), matcher::exists());
    t.finish();
}

const DEBOUNCE: Duration = Duration::from_millis(100);

/// Sleeps [`DEBOUNCE`] on the runtime's clock from `init_state`, recording
/// when it started, then sets `done`.
#[derive(Clone, StatefulView)]
struct Debounce {
    started: Rc<Cell<Option<Instant>>>,
    done: Rc<Cell<bool>>,
}

struct DebounceState {
    view: Debounce,
    task: Option<flui_scheduler::TaskToken>,
}

impl StatefulView for Debounce {
    type State = DebounceState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        DebounceState {
            view: self.clone(),
            task: None,
        }
    }
}

impl ViewState<Debounce> for DebounceState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let timer: flui_scheduler::TimerHandle = ctx.timer().expect("a hosted tree has a timer");
        self.view.started.set(Some(timer.now()));
        let sleep = timer.sleep(DEBOUNCE);
        let done = Rc::clone(&self.view.done);
        self.task = ctx.async_driver().map(|driver| {
            driver.spawn_local(Box::pin(async move {
                sleep.await;
                done.set(true);
            }))
        });
    }

    fn build(&self, _view: &Debounce, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("debouncing")
    }
}

/// An expectation lives on the connection's clock: a timer the application waits for fires while it
/// holds out, and once nothing is left to wait for it ends idle, without spending its limit.
#[test]
fn an_expectation_waits_for_a_timer_and_ends_once_nothing_is_due() {
    let view = Debounce {
        started: Rc::default(),
        done: Rc::default(),
    };
    let (started, done) = (Rc::clone(&view.started), Rc::clone(&view.done));
    let mut t = Tester::mount(view);
    assert!(started.get().is_some(), "init_state ran");
    let short = Duration::from_millis(5);
    // The sleep began by the time the mount returned, so it is at most `DEBOUNCE` away.
    t.pump_for(DEBOUNCE.saturating_sub(short * 4));
    assert!(!done.get(), "the deadline is still to come");

    let before = t.connection().now();
    let error = t
        .try_expect(&find::text("settled"), matcher::exists())
        .expect_err("nothing shows it");
    assert!(
        matches!(
            error,
            TestError::Unsatisfied {
                end: flui_protocol::wait::WaitEnd::Idle,
                ..
            }
        ),
        "{error}"
    );
    drop(error);
    let waited = t.connection().now().time.saturating_sub(before.time);
    assert!(done.get(), "the timer fired");
    assert!(
        waited <= short * 5,
        "it ended with the timer, not at its limit: {waited:?}"
    );
    t.finish();
}

/// A find searches the whole built tree: a row a list keeps in its cache past its viewport is
/// found, though the window shows the spot it lies on, and a tap on it fails its `visible` check.
#[test]
fn a_row_past_a_lists_viewport_is_found_and_a_tap_on_it_is_not_visible() {
    use flui_protocol::act::ActionabilityCheck;
    use flui_testing::scenario::WindowSpec;
    use flui_widgets::ListView;

    let items: Vec<_> = (0..40)
        .map(|index| Text::new(format!("Item {index}")))
        .collect();
    let list = Center::new().child(SizedBox::new(100.0, 100.0).child(ListView::new(50.0, items)));
    let mut t = Tester::mount_in(list, WindowSpec::new(400, 400));
    assert!(t.is_visible(&find::text("Item 1")), "in view");
    for row in ["Item 2", "Item 4"] {
        let past = find::text(row);
        assert_eq!(
            t.find_all(&past.clone().all()).len(),
            1,
            "{row} is built and found"
        );
        assert!(!t.is_visible(&past), "{row} lies past the viewport's edge");
        let tapped = t.try_tap(&past);
        assert!(
            matches!(
                tapped,
                Err(TestError::NotActionable {
                    check: Some(ActionabilityCheck::Visible),
                    ..
                })
            ),
            "{row}: a tap on it is not visible: {tapped:?}"
        );
    }
    assert!(
        t.find_all(&find::text("Item 39").all()).is_empty(),
        "never built"
    );
    t.finish();
}

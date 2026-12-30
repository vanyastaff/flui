//! [`Shortcuts`], [`CallbackShortcuts`], the intent/action bridge, Tab
//! traversal and activation keys against a mounted tree. `activator_tests`
//! pins `SingleActivator` matching on its own.

pub(crate) mod intent_tests {

    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_interaction::focus::FocusNode;
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers},
    };
    use flui_widgets::SizedBox;
    use flui_widgets::{Actions, CallbackAction, Focus, Intent, Shortcuts, SingleActivator};

    use crate::common::harness::mount;

    struct SaveIntent;
    impl Intent for SaveIntent {}

    fn ctrl_s() -> KeyEvent {
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::character("s"),
            Code::KeyS,
            EventTime::from_nanos(0),
        )
        .with_modifiers(Modifiers::CONTROL)
    }

    /// `Shortcuts` end to end (ADR-0023): Ctrl+S bubbles from the focused field,
    /// `Shortcuts` maps it to `SaveIntent`, and the enclosing `Actions` chain
    /// invokes the bound action; the event is consumed.
    ///
    /// Red-check: drop the `resolve` call from `Shortcuts::build`'s handler —
    /// nothing runs and dispatch reports unhandled.
    /// ```diff
    /// src/interaction/shortcuts.rs
    ///                      // the invocation.
    /// -                    Some(action) => action.invoke_for_key(ctx, intent),
    /// +                    Some(_) => KeyEventResult::Ignored,
    /// ```
    pub(crate) fn a_shortcut_dispatches_its_intent_through_the_actions_chain() {
        let saves = Arc::new(AtomicUsize::new(0));
        let field = FocusNode::with_debug_label("intent-field");

        let saves_for_action = Arc::clone(&saves);
        let harness = mount(
            Actions::new(
                Shortcuts::new(Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&field)))
                    .shortcut(SingleActivator::character("s").control(), SaveIntent),
            )
            .action(CallbackAction::new(move |_ctx, _intent: &SaveIntent| {
                saves_for_action.fetch_add(1, Ordering::SeqCst);
            })),
        );
        let manager = harness.focus_manager();
        let _ = field.request_focus();

        assert!(
            manager.dispatch_key_event(&ctrl_s()).is_handled(),
            "consumed"
        );
        assert_eq!(saves.load(Ordering::SeqCst), 1, "the action ran");

        // Bare "s" does not match the activator: unhandled, nothing runs.
        assert!(
            !manager
                .dispatch_key_event(&ctrl_s().with_modifiers(Modifiers::NONE))
                .is_handled()
        );
        assert_eq!(saves.load(Ordering::SeqCst), 1);
    }

    /// Complete character strings resolve through the primary focus's action
    /// chain. This consumer contract already holds independently of how a
    /// backend admits its logical key value.
    pub(crate) fn a_multiscalar_character_shortcut_reaches_the_focused_action() {
        for (character, truncated) in [("ḍ̇", "ḍ"), ("का", "क")] {
            let saves = Rc::new(Cell::new(0));
            let field = FocusNode::with_debug_label("multiscalar-shortcut-field");
            let saves_for_action = Rc::clone(&saves);
            // The action is below Shortcuts: only the focused field sees its
            // chain, so resolving at the shortcut node cannot run it.
            let harness = mount(
                Shortcuts::new(
                    Actions::new(
                        Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&field)),
                    )
                    .action(CallbackAction::new(
                        move |_ctx, _intent: &SaveIntent| {
                            saves_for_action.set(saves_for_action.get() + 1);
                        },
                    )),
                )
                .shortcut(
                    SingleActivator::character(character)
                        .control()
                        .allow_repeats(false),
                    SaveIntent,
                ),
            );
            let manager = harness.focus_manager();
            let _ = field.request_focus();
            assert!(
                field.has_primary_focus(),
                "{character:?}: mounted primary focus"
            );

            let event = |state: KeyState, text: &str| {
                KeyEvent::new(
                    state,
                    Key::character(text),
                    Code::Unidentified,
                    EventTime::from_nanos(0),
                )
                .with_modifiers(Modifiers::CONTROL)
            };
            assert!(
                manager
                    .dispatch_key_event(&event(KeyState::Down(KeyPress::First), character))
                    .is_handled(),
                "{character:?}: the complete character invokes its action"
            );
            assert_eq!(saves.get(), 1, "{character:?}: the focused action ran");

            for (case, rejected) in [
                (
                    "truncated character",
                    event(KeyState::Down(KeyPress::First), truncated),
                ),
                ("release", event(KeyState::Up, character)),
                (
                    "disallowed repeat",
                    event(KeyState::Down(KeyPress::AutoRepeat), character),
                ),
                (
                    "extra modifier",
                    event(KeyState::Down(KeyPress::First), character)
                        .with_modifiers(Modifiers::CONTROL | Modifiers::SHIFT),
                ),
            ] {
                assert!(
                    !manager.dispatch_key_event(&rejected).is_handled(),
                    "{character:?}: {case} is not consumed"
                );
                assert_eq!(
                    saves.get(),
                    1,
                    "{character:?}: {case} does not run the action"
                );
            }

            assert!(
                manager
                    .dispatch_key_event(&event(KeyState::Down(KeyPress::First), character))
                    .is_handled(),
                "{character:?}: the next matching press still reaches the action"
            );
            assert_eq!(saves.get(), 2, "{character:?}: the next action ran");
        }
    }
}

pub(crate) mod tab_tests {
    use std::cell::Cell;
    use std::rc::{Rc, Weak};

    use flui_interaction::focus::{
        FocusAttachment, FocusDetachOutcome, FocusNode, FocusScopeNode, FocusTraversalPolicy,
        ReadingOrderPolicy,
    };
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey},
    };
    use flui_view::ViewExt;
    use flui_view::prelude::*;
    use flui_widgets::{Focus, FocusScope};
    use flui_widgets::{Positioned, SizedBox, Stack};

    use crate::common::harness::mount;

    fn tab(shift: bool) -> KeyEvent {
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::Named(NamedKey::Tab),
            Code::Tab,
            EventTime::from_nanos(0),
        )
        .with_modifiers(if shift {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        })
    }

    #[derive(Debug)]
    struct ReplacingPolicy {
        scope: Weak<FocusScopeNode>,
        retired: Rc<Cell<bool>>,
    }

    impl FocusTraversalPolicy for ReplacingPolicy {
        fn order(&self, nodes: &mut [Rc<FocusNode>]) {
            self.scope
                .upgrade()
                .expect("the mounted scope remains alive")
                .set_traversal_policy(Rc::new(ReadingOrderPolicy));
            ReadingOrderPolicy.order(nodes);
            nodes.reverse();
        }
    }

    impl Drop for ReplacingPolicy {
        fn drop(&mut self) {
            let Some(scope) = self.scope.upgrade() else {
                return;
            };
            let live_nodes = scope.sorted_traversal_order(None).len();
            scope.set_traversal_policy(Rc::new(ReadingOrderPolicy));
            self.retired.set(live_nodes == 3);
        }
    }

    /// **Tab works, end to end** (ADR-0026): a real key event enters
    /// `dispatch_key_event`, bubbles from the focused field (ADR-0023),
    /// matches the `Shortcuts` activator, resolves `NextFocusIntent` through
    /// the enclosing `Actions`, and moves the focus in reading order.
    ///
    /// The traversal actions come from `DefaultFocusTraversal`, which the
    /// harness's `HeadlessHost` installs through `app_root`.
    pub(crate) fn tab_and_shift_tab_move_the_focus_through_the_actions_chain() {
        let scope = FocusScopeNode::with_debug_label("tab-scope");
        let left = FocusNode::with_debug_label("left");
        let middle = FocusNode::with_debug_label("middle");
        let right = FocusNode::with_debug_label("right");

        let field = |x: f64, node: &Rc<FocusNode>| {
            Positioned::new(Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(node)))
                .left(x)
                .top(0.0)
                .width(10.0)
                .height(10.0)
                .into_view()
                .boxed()
        };

        let harness = mount(FocusScope::with_external_node(
            Rc::clone(&scope),
            Stack::new(vec![
                field(0.0, &left),
                field(20.0, &middle),
                field(40.0, &right),
            ]),
        ));
        let manager = harness.focus_manager();
        let _ = left.request_focus();

        assert!(
            manager.dispatch_key_event(&tab(false)).is_handled(),
            "Tab is consumed"
        );
        assert!(
            middle.has_primary_focus(),
            "Tab moved the focus to the next node in reading order"
        );

        assert!(
            manager.dispatch_key_event(&tab(true)).is_handled(),
            "Shift+Tab too"
        );
        assert!(left.has_primary_focus(), "and it stepped back");

        // Begin inside the order so the outgoing-policy assertion does not
        // depend on what happens when traversal reaches a scope edge.
        let _ = middle.request_focus();
        assert!(middle.has_primary_focus());
        let retired = Rc::new(Cell::new(false));
        scope.set_traversal_policy(Rc::new(ReplacingPolicy {
            scope: Rc::downgrade(&scope),
            retired: Rc::clone(&retired),
        }));
        assert!(manager.dispatch_key_event(&tab(false)).is_handled());
        assert!(
            left.has_primary_focus(),
            "the current key uses the outgoing reverse reading-order policy"
        );
        assert!(
            retired.get(),
            "policy destruction can reenter the same scope"
        );
        assert!(manager.dispatch_key_event(&tab(false)).is_handled());
        assert!(
            middle.has_primary_focus(),
            "the next key uses the replacement reading-order policy"
        );
    }

    #[derive(Debug)]
    struct PolicyCapture {
        drops: Rc<Cell<usize>>,
        panic: bool,
    }

    impl Drop for PolicyCapture {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            assert!(!self.panic, "first policy capture retirement");
        }
    }

    #[derive(Debug)]
    struct UnwindingPolicy {
        scope: Weak<FocusScopeNode>,
        detached_candidate: FocusAttachment,
        panic_sort: bool,
        capture: PolicyCapture,
    }

    impl FocusTraversalPolicy for UnwindingPolicy {
        fn order(&self, nodes: &mut [Rc<FocusNode>]) {
            let _ = &self.capture;
            self.scope
                .upgrade()
                .expect("the mounted scope remains alive")
                .set_traversal_policy(Rc::new(ReadingOrderPolicy));
            assert_eq!(
                self.detached_candidate.detach(),
                FocusDetachOutcome::Detached
            );
            assert!(!self.panic_sort, "first traversal sort failure");
            nodes.reverse();
        }
    }

    struct CandidateCapture(Rc<Cell<usize>>);

    impl Drop for CandidateCapture {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    /// Selects the policy-retirement case in a child process of
    /// `contracts::focus_actions_and_shortcuts`, which then runs only it.
    const POLICY_CHILD: &str = "FLUI_TAB_POLICY_UNWIND_CHILD";
    /// A child that ran the case to completion exits with this status, so a
    /// filter that matched no test (status 0) does not pass for one.
    const CHILD_COMPLETED: i32 = 86;

    /// In the child process, run the policy-retirement case alone and exit.
    pub(crate) fn run_policy_child_if_requested() {
        if std::env::var_os(POLICY_CHILD).is_some() {
            policy_and_candidate_retirement_child();
            std::process::exit(CHILD_COMPLETED);
        }
    }

    /// A capture destroyed during the failed traversal would abort on a
    /// regression, so the case runs in a child process.
    pub(crate) fn tab_traversal_preserves_failure_before_policy_and_candidate_retirement() {
        let mut child = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "contracts::focus_actions_and_shortcuts",
                "--nocapture",
            ])
            .env(POLICY_CHILD, "1")
            .env("RUST_BACKTRACE", "0")
            .env("RUST_LIB_BACKTRACE", "0")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn policy retirement child");
        let mut stderr = child.stderr.take().expect("child stderr");
        let stderr_reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut stderr, &mut bytes).expect("read child stderr");
            bytes
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll policy retirement child") {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                child
                    .kill()
                    .expect("stop timed-out policy retirement child");
                child.wait().expect("reap policy retirement child");
                stderr_reader.join().expect("child stderr reader");
                panic!("policy retirement child timed out");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let stderr = stderr_reader.join().expect("child stderr reader");
        assert_eq!(
            status.code(),
            Some(CHILD_COMPLETED),
            "policy retirement child failed: {status}
{}",
            String::from_utf8_lossy(&stderr)
        );
    }

    fn policy_and_candidate_retirement_child() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        for (panic_sort, panic_capture, expected, expected_policy_drops) in [
            (true, false, "first traversal sort failure", 1),
            (false, true, "first policy capture retirement", 1),
        ] {
            let scope = FocusScopeNode::with_debug_label("policy-retirement-scope");
            let left = FocusNode::with_debug_label("left");
            let middle = FocusNode::with_debug_label("middle");
            let right = FocusNode::with_debug_label("right");
            let field = |x: f64, node: &Rc<FocusNode>| {
                Positioned::new(Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(node)))
                    .left(x)
                    .top(0.0)
                    .width(10.0)
                    .height(10.0)
                    .into_view()
                    .boxed()
            };
            let harness = mount(FocusScope::with_external_node(
                Rc::clone(&scope),
                Stack::new(vec![
                    field(0.0, &left),
                    field(20.0, &middle),
                    field(40.0, &right),
                ]),
            ));
            let manager = harness.focus_manager();
            let _ = left.request_focus();

            let policy_drops = Rc::new(Cell::new(0));
            let candidate_drops = Rc::new(Cell::new(0));
            let candidate = FocusNode::with_debug_label("detached-policy-candidate");
            candidate
                .register_context(Rc::new((
                    CandidateCapture(Rc::clone(&candidate_drops)),
                    CandidateCapture(Rc::clone(&candidate_drops)),
                )))
                .relinquish();
            let detached_candidate = scope.attach_node(&candidate).expect("attach candidate");
            drop(candidate);
            scope.set_traversal_policy(Rc::new(UnwindingPolicy {
                scope: Rc::downgrade(&scope),
                detached_candidate,
                panic_sort,
                capture: PolicyCapture {
                    drops: Rc::clone(&policy_drops),
                    panic: panic_capture,
                },
            }));

            let outcome = catch_unwind(AssertUnwindSafe(|| {
                manager.dispatch_key_event(&tab(false)).is_handled()
            }));
            let payload = outcome.expect_err("the first traversal failure propagates");
            assert_eq!(
                flui_foundation::panic::payload_text(payload.as_ref()),
                Some(expected)
            );
            flui_foundation::panic::discard_payload(payload);
            assert_eq!(policy_drops.get(), expected_policy_drops);
            assert_eq!(
                candidate_drops.get(),
                2,
                "the detached candidate's captures are destroyed once (ADR-0281)"
            );
            assert!(
                left.has_primary_focus(),
                "the failed sort published no focus step"
            );
            assert!(manager.dispatch_key_event(&tab(false)).is_handled());
            assert!(
                middle.has_primary_focus(),
                "the replacement policy serves the next key"
            );
            assert!(manager.dispatch_key_event(&tab(true)).is_handled());
            assert!(left.has_primary_focus());
        }
    }
}

pub(crate) mod activation_tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_interaction::focus::FocusNode;
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey},
    };
    use flui_widgets::SizedBox;
    use flui_widgets::{Actions, ActivateIntent, CallbackAction, Focus};

    use crate::common::harness::mount;

    fn key_down(key: Key) -> KeyEvent {
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            key,
            Code::Unidentified,
            EventTime::from_nanos(0),
        )
    }

    fn key_up(key: Key) -> KeyEvent {
        KeyEvent::new(
            KeyState::Up,
            key,
            Code::Unidentified,
            EventTime::from_nanos(0),
        )
    }

    /// Enter, Space and Select activate the focused control through the
    /// root bindings — `WidgetsApp`'s `_defaultShortcuts` (`app.dart:1265-1269`,
    /// tag `3.44.0`) — and an activation key no control claims keeps bubbling.
    ///
    /// Red-check: drop the three `ActivateIntent` bindings from
    /// `DefaultFocusTraversal` — every dispatch is ignored.
    /// ```diff
    /// src/interaction/shortcuts.rs
    /// -            .shortcut(
    /// -                once(SingleActivator::named(NamedKey::Enter)),
    /// -                ActivateIntent,
    /// -            )
    /// -            .shortcut(once(SingleActivator::character(" ")), ActivationPressIntent)
    /// -            .shortcut(SingleActivator::character(" ").on_release(), ActivateIntent)
    /// -            .shortcut(
    /// -                once(SingleActivator::named(NamedKey::Select)),
    /// -                ActivateIntent,
    /// -            )
    /// ```
    pub(crate) fn enter_space_and_select_activate_the_focused_control() {
        let runs = Rc::new(Cell::new(0));
        let button = FocusNode::with_debug_label("button");
        let counted = Rc::clone(&runs);
        let harness = mount(
            Actions::new(Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&button)))
                .action(CallbackAction::new(move |_ctx, _: &ActivateIntent| {
                    counted.set(counted.get() + 1);
                })),
        );
        let manager = harness.focus_manager();
        let _ = button.request_focus();

        for key in [Key::Named(NamedKey::Enter), Key::Named(NamedKey::Select)] {
            assert!(
                manager
                    .dispatch_key_event(&key_down(key.clone()))
                    .is_handled(),
                "{key:?} is consumed"
            );
            let _ = manager.dispatch_key_event(&key_up(key));
        }
        // Space activates on its release.
        let _ = manager.dispatch_key_event(&key_down(Key::character(" ")));
        assert_eq!(runs.get(), 2, "Space's key-down does not activate");
        assert!(
            manager
                .dispatch_key_event(&key_up(Key::character(" ")))
                .is_handled(),
            "Space's release is consumed"
        );
        assert_eq!(runs.get(), 3, "each key activated the control once");
    }
}

/// Shortcut callbacks and actions receive the key event's `EventContext`
/// (ADR-0086): they write signals directly, and the signal's reader
/// rebuilds on the next frame.
pub(crate) mod event_context_tests {
    use std::rc::Rc;

    use flui_interaction::focus::FocusNode;
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers},
    };
    use flui_view::prelude::*;
    use flui_widgets::SizedBox;
    use flui_widgets::{
        Actions, CallbackAction, CallbackShortcuts, Focus, Intent, Shortcuts, SingleActivator,
    };

    use crate::common::harness::{Harness, mount};
    use crate::common::{ProbeSignals, SignalProbe};

    struct SaveIntent;
    impl Intent for SaveIntent {}

    fn ctrl_s() -> KeyEvent {
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::character("s"),
            Code::KeyS,
            EventTime::from_nanos(0),
        )
        .with_modifiers(Modifiers::CONTROL)
    }

    fn field(node: &Rc<FocusNode>) -> Focus {
        Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(node))
    }

    fn press_ctrl_s(harness: &Harness, node: &Rc<FocusNode>) -> bool {
        let _ = node.request_focus();
        harness
            .focus_manager()
            .dispatch_key_event(&ctrl_s())
            .is_handled()
    }

    pub(crate) fn callback_shortcut_writes_a_signal_and_rebuilds_its_reader() {
        let node = FocusNode::with_debug_label("shortcut-write-field");
        let probe_node = Rc::clone(&node);
        let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
            CallbackShortcuts::new(field(&probe_node))
                .binding(SingleActivator::character("s").control(), move |ctx| {
                    count.update(ctx, |n| *n += 1)
                })
        });
        let mut harness = mount(probe.view());

        assert!(
            press_ctrl_s(&harness, &node),
            "the binding consumed the key"
        );
        assert_eq!(probe.value(), Ok(1), "the write landed at dispatch");
        harness.tick();
        assert_eq!(probe.reads(), [0, 1], "and the reader rebuilt once");
    }

    pub(crate) fn a_refused_write_in_a_callback_shortcut_is_reported_not_panicked() {
        let node = FocusNode::with_debug_label("shortcut-refused-field");
        let probe_node = Rc::clone(&node);
        let probe = SignalProbe::new(move |ProbeSignals { released, .. }| {
            CallbackShortcuts::new(field(&probe_node))
                .binding(SingleActivator::character("s").control(), move |ctx| {
                    released.set(ctx, 1)
                })
        });
        let mut harness = mount(probe.view());

        let (consumed, log) = flui_testing::log_capture::capture(|| press_ctrl_s(&harness, &node));

        assert!(consumed, "the binding still fired");
        assert!(
            log.contains("an event callback's signal write was refused"),
            "the refusal is logged at the dispatch boundary: {log}"
        );
        harness.tick();
        assert_eq!(probe.value(), Ok(0), "other state is intact");
    }

    pub(crate) fn a_shortcut_action_writes_through_the_key_events_ctx() {
        let node = FocusNode::with_debug_label("action-write-field");
        let probe_node = Rc::clone(&node);
        let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
            Actions::new(
                Shortcuts::new(field(&probe_node))
                    .shortcut(SingleActivator::character("s").control(), SaveIntent),
            )
            .action(CallbackAction::new(move |ctx, _: &SaveIntent| {
                count.update(ctx, |n| *n += 1)
            }))
        });
        let mut harness = mount(probe.view());

        assert!(press_ctrl_s(&harness, &node), "the action consumed the key");
        assert_eq!(probe.value(), Ok(1));
        harness.tick();
        assert_eq!(probe.reads(), [0, 1], "the reader rebuilt once");
    }

    pub(crate) fn a_refused_write_in_a_shortcut_action_is_reported_not_panicked() {
        let node = FocusNode::with_debug_label("action-refused-field");
        let probe_node = Rc::clone(&node);
        let probe = SignalProbe::new(move |ProbeSignals { released, .. }| {
            Actions::new(
                Shortcuts::new(field(&probe_node))
                    .shortcut(SingleActivator::character("s").control(), SaveIntent),
            )
            .action(CallbackAction::new(move |ctx, _: &SaveIntent| {
                released.set(ctx, 1)
            }))
        });
        let mut harness = mount(probe.view());

        let (consumed, log) = flui_testing::log_capture::capture(|| press_ctrl_s(&harness, &node));

        assert!(consumed, "the action still counts as performed");
        assert!(
            log.contains("an event callback's signal write was refused"),
            "the refusal is logged at the dispatch boundary: {log}"
        );
        harness.tick();
        assert_eq!(probe.value(), Ok(0), "other state is intact");
    }

    /// A closure bound with `let` before it reaches `CallbackAction::new`
    /// names its borrowed intent through `callback_ref`.
    pub(crate) fn a_let_bound_action_closure_compiles_through_callback_ref() {
        let node = FocusNode::with_debug_label("action-let-bound-field");
        let probe_node = Rc::clone(&node);
        let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
            let save = callback_ref(move |ctx, _intent: &SaveIntent| count.set(ctx, 9));
            Actions::new(
                Shortcuts::new(field(&probe_node))
                    .shortcut(SingleActivator::character("s").control(), SaveIntent),
            )
            .action(CallbackAction::new(save))
        });
        let harness = mount(probe.view());

        assert!(press_ctrl_s(&harness, &node));
        assert_eq!(probe.value(), Ok(9));
    }
}

pub(crate) mod activator_tests {
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers},
    };
    use flui_widgets::SingleActivator;

    fn down(character: &str, modifiers: Modifiers) -> KeyEvent {
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::character(character),
            Code::Unidentified,
            EventTime::from_nanos(0),
        )
        .with_modifiers(modifiers)
    }

    /// A character Shift produces (`?` is Shift+/ on a US keyboard) is
    /// reachable with `character_ignoring_shift`, while the other modifiers still match
    /// exactly; without it the exact-Shift rule keeps `?` unreachable there.
    pub(crate) fn a_shift_produced_character_matches_when_shift_is_ignored() {
        let question = SingleActivator::character_ignoring_shift("?");
        assert!(
            question.matches(&down("?", Modifiers::SHIFT)),
            "US layout: Shift+/"
        );
        assert!(
            question.matches(&down("?", Modifiers::NONE)),
            "a layout with a ? key"
        );
        assert!(
            !question.matches(&down("?", Modifiers::SHIFT | Modifiers::CONTROL)),
            "Ctrl+? is a different shortcut"
        );
        assert!(
            !question.matches(&down("/", Modifiers::SHIFT)),
            "the character decides"
        );

        let exact = SingleActivator::character("?");
        assert!(
            !exact.matches(&down("?", Modifiers::SHIFT)),
            "the exact rule is unchanged for activators that do not opt out"
        );
    }

    /// Ctrl+С on a Russian layout produces `с` on the physical C key: the
    /// copy shortcut must still fire. A layout that has the Latin letter
    /// (AZERTY puts A where QWERTY has Q) keeps matching by what the key
    /// produced, and a plain Cyrillic letter is not the command chord.
    ///
    /// Red-check: drop `matches_latin_position` from `SingleActivator::matches`
    /// and the first row fails.
    /// ```diff
    /// src/interaction/shortcuts.rs
    /// -            && (trigger_matches(&self.trigger, &event.key) || self.matches_latin_position(event))
    /// +            && trigger_matches(&self.trigger, &event.key)
    /// ```
    pub(crate) fn a_command_chord_on_a_non_latin_layout_matches_by_its_physical_key() {
        let on = |produced: &str, code: Code, modifiers: Modifiers| {
            KeyEvent::new(
                KeyState::Down(KeyPress::First),
                Key::character(produced),
                code,
                EventTime::from_nanos(0),
            )
            .with_modifiers(modifiers)
        };
        let copy = SingleActivator::character("c").control();
        let copy_on_mac = SingleActivator::character("c").meta();
        assert!(
            copy.matches(&on("с", Code::KeyC, Modifiers::CONTROL)),
            "Russian layout, Ctrl+С on the C key"
        );
        assert!(
            copy_on_mac.matches(&on("с", Code::KeyC, Modifiers::META)),
            "Russian layout, Cmd+С on the C key"
        );
        assert!(
            SingleActivator::character("c")
                .alt()
                .matches(&on("с", Code::KeyC, Modifiers::ALT)),
            "Russian layout, Alt+С on the C key"
        );
        for (typed, code, letter) in [("‡", Code::KeyA, "a"), ("ç", Code::KeyC, "c")] {
            let chord = SingleActivator::character(letter).alt();
            let option = on(typed, code, Modifiers::ALT);
            assert!(!chord.matches(&option), "Option types {typed} on a Mac");
        }
        assert!(
            SingleActivator::character("5").control().matches(&on(
                "٥",
                Code::Digit5,
                Modifiers::CONTROL
            )),
            "Arabic-Indic digit on the 5 key"
        );
        assert!(
            SingleActivator::character("[").meta().matches(&on(
                "х",
                Code::BracketLeft,
                Modifiers::META
            )),
            "Russian layout, Cmd+Х on the bracket key (the macOS back chord)"
        );
        assert!(
            SingleActivator::character("{").meta().shift().matches(&on(
                "Х",
                Code::BracketLeft,
                Modifiers::META | Modifiers::SHIFT
            )),
            "Russian layout, Cmd+Shift+Х names the shifted US symbol of the bracket key"
        );
        assert!(
            !copy.matches(&on("с", Code::KeyC, Modifiers::NONE)),
            "typing с is not the chord"
        );
        assert!(
            !SingleActivator::character("c").matches(&on("с", Code::KeyC, Modifiers::NONE)),
            "a chordless activator is never matched by a foreign letter"
        );
        assert!(
            !copy.matches(&on("м", Code::KeyV, Modifiers::CONTROL)),
            "the physical key decides, not the Cyrillic letter"
        );
        assert!(
            !copy.matches(&on("q", Code::KeyA, Modifiers::CONTROL)),
            "an ASCII layout keeps matching by what the key produced"
        );
    }
}

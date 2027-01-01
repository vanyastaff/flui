//! [`EditableText`] against a mounted tree: focus and enablement, submit
//! keys, the IME session and its cursor-area loop, pointer selection, the
//! obscured-text mapping as the render object sees it, and composing-region
//! paint.
//!
//! The tests of the pointer, the selection contacts, the painted highlight, the ambient
//! direction and the obscured text run on the scenario tester. The others stay on the widget
//! harness, each for a read or a verb the tester does not give; what is missing is listed
//! under ADR-0400 in `docs/gaps.md`:
//!
//! - those that mount an input-method host (`mount_with_ime`, `mount_with_push_ime`) share that
//!   need: they read the host's text store, its recorded calls or its clients, or send it
//!   events, or read the platform clipboard;
//! - `a_field_measures_and_hit_tests_the_current_text_scale` reads the render object's
//!   intrinsic dimensions (`Frame::read` takes `&R`, `crates/flui-testing/src/frame.rs:255`,
//!   and an intrinsic needs the owner);
//! - `text_store::editable_paint_places_long_text_under_the_viewport_clip` reads each
//!   picture's ancestors in the layer tree with their clip behaviour and width, where
//!   `Frame::layers` names kinds only (`crates/flui-testing/src/frame/layers.rs:12`);
//! - `arrow_keys_step_toward_the_side_of_the_line_they_name` asserts that the field consumed
//!   each key, which `Tester::press_keys` does not answer
//!   (`crates/flui-testing/src/scenario/tester.rs:612`).

use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_objects::RenderEditable;
use flui_platform::{
    EventTime,
    input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers},
};
use flui_widgets::{EditableText, TextEditingController};
use std::time::Duration;

use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_widgets::Semantics;

use flui_testing::scenario::HeldPointer;

/// `field`, heard as "Field", as an application's field is.
fn named_field(field: EditableText) -> Semantics {
    Semantics::new().label("Field").child(field)
}

/// The window point `dx`, `dy` from the top left of the one field the test mounted.
fn field_point(t: &mut Tester, dx: f64, dy: f64) -> LogicalPoint {
    let origin = t
        .frame()
        .only::<RenderEditable>()
        .expect("the test mounts one field")
        .rect()
        .expect("the field is laid out and placed")
        .origin();
    LogicalPoint::new(origin.x + dx, origin.y + dy)
}

/// Platform requests travel through the real UI runtime inbox and the mounted
/// EditableText producer; no callback or controller setter stands in for them.
pub(crate) mod native_actions {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use flui_interaction::focus::FocusNode;
    use flui_rendering::pipeline::PipelineCell;
    use flui_testing::a11y::Role;
    use flui_testing::a11y::{A11yTree, Action, ActionData, ActionRequest, NodeId, TreeId};
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
    use flui_view::prelude::*;
    use flui_widgets::{EditableText, SizedBox, TextEditingController};

    use crate::common::SignalProbe;

    // The host acquires only the published-tree inspection capability, at
    // the same lifecycle boundary a consumer acquires frame capabilities.
    #[derive(Clone, StatefulView)]
    struct FieldHost {
        pipeline: Rc<RefCell<Option<PipelineCell>>>,
        child: BoxedView,
    }

    struct FieldHostState {
        pipeline: Rc<RefCell<Option<PipelineCell>>>,
    }

    impl std::fmt::Debug for FieldHostState {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("FieldHostState").finish()
        }
    }

    impl StatefulView for FieldHost {
        type State = FieldHostState;

        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            FieldHostState {
                pipeline: Rc::clone(&self.pipeline),
            }
        }
    }

    impl ViewState<FieldHost> for FieldHostState {
        fn init_state(&mut self, ctx: &dyn LifecycleContext) {
            *self.pipeline.borrow_mut() = ctx.pipeline_owner();
        }

        fn build(&self, view: &FieldHost, _ctx: &dyn BuildContext) -> impl IntoView {
            view.child.clone()
        }
    }

    struct Fixture {
        t: Tester,
        probe: SignalProbe,
        controller: Rc<RefCell<TextEditingController>>,
        node: Rc<RefCell<Rc<FocusNode>>>,
        enabled: Rc<Cell<bool>>,
        shown: Rc<Cell<bool>>,
        changed: Rc<RefCell<Vec<String>>>,
        pipeline: Rc<RefCell<Option<PipelineCell>>>,
        revision: Rc<RefCell<Option<Signal<u32>>>>,
    }

    impl Fixture {
        fn new() -> Self {
            Self::with_field("abc", false)
        }

        /// A field showing `text`, hiding it behind the mask when `obscure`.
        fn with_field(text: &str, obscure: bool) -> Self {
            let controller = Rc::new(RefCell::new(TextEditingController::with_text(text)));
            let node = Rc::new(RefCell::new(FocusNode::with_debug_label("native field")));
            let enabled = Rc::new(Cell::new(true));
            let shown = Rc::new(Cell::new(true));
            let changed = Rc::new(RefCell::new(Vec::new()));
            let pipeline = Rc::new(RefCell::new(None));
            let revision = Rc::new(RefCell::new(None));
            let revision_sink = Rc::clone(&revision);
            let (document, focus, active, visible, changes, capture) = (
                Rc::clone(&controller),
                Rc::clone(&node),
                Rc::clone(&enabled),
                Rc::clone(&shown),
                Rc::clone(&changed),
                Rc::clone(&pipeline),
            );
            let probe = SignalProbe::new(move |signals| {
                *revision_sink.borrow_mut() = Some(signals.count);
                let child = if visible.get() {
                    let changes = Rc::clone(&changes);
                    EditableText::new(document.borrow().clone(), Rc::clone(&focus.borrow()))
                        .semantic_label("Field")
                        .enabled(active.get())
                        .obscure_text(obscure)
                        .on_changed(move |ctx, text| {
                            changes.borrow_mut().push(text.to_owned());
                            signals.count.update(ctx, |n| *n += 1)
                        })
                        .boxed()
                } else {
                    SizedBox::new(1.0, 1.0).boxed()
                };
                FieldHost {
                    pipeline: Rc::clone(&capture),
                    child,
                }
            });
            let t = Tester::mount_in(probe.view(), TestWindow::new(WindowSpec::new(400, 100)));
            Self {
                t,
                probe,
                controller,
                node,
                enabled,
                shown,
                changed,
                pipeline,
                revision,
            }
        }

        fn pump(&mut self) {
            self.t.pump();
        }

        fn rebuild(&mut self) {
            self.probe
                .write(|ctx| {
                    self.revision
                        .borrow()
                        .expect("mounted signal")
                        .update(ctx, |n| *n += 1)
                })
                .expect("live rebuild signal");
            self.pump();
        }

        fn tree(&self) -> A11yTree {
            let pipeline = self.pipeline.borrow().clone().expect("lifecycle pipeline");
            A11yTree::new(pipeline.with(|owner| {
                owner
                    .semantics_owner()
                    .and_then(|owner| owner.to_accesskit_tree_update(None))
                    .expect("published semantics")
            }))
        }

        fn id(&self) -> NodeId {
            let tree = self.tree();
            tree.find(Role::TextInput)
                .or_else(|_| tree.find(Role::PasswordInput))
                .expect("sole field")
                .id()
        }

        fn request(&mut self, action: Action, id: NodeId, data: Option<ActionData>) {
            let listener = self.t.platform().accessibility_listener();
            listener(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: id,
                data,
            });
        }

        fn set_text(&mut self, text: &str) {
            self.request(
                Action::SetValue,
                self.id(),
                Some(ActionData::Value(text.into())),
            );
            self.pump();
        }
    }

    #[test]
    pub(crate) fn queued_focus_and_text_reach_the_current_field_and_event_context() {
        let mut fixture = Fixture::new();
        let tree = fixture.tree();
        let field = tree.find(Role::TextInput).expect("sole field");
        assert!(field.supports_action(Action::Focus));
        assert!(field.supports_action(Action::SetValue));
        assert!(!fixture.node.borrow().has_primary_focus());
        fixture.set_text("unfocused");
        assert_eq!(fixture.controller.borrow().text(), "unfocused");
        assert!(
            !fixture.node.borrow().has_primary_focus(),
            "SetValue does not move focus"
        );
        fixture.request(Action::Focus, field.id(), None);
        assert!(
            !fixture.node.borrow().has_primary_focus(),
            "platform request is queued"
        );
        fixture.pump();
        assert!(fixture.node.borrow().has_primary_focus());
        assert!(
            fixture.node.borrow().has_visible_focus(),
            "focus assistive technology moved is shown, as on any control"
        );
        assert!(fixture.t.platform().takes_text());
        assert_eq!(
            fixture.tree().focus().map(|node| node.id()),
            Some(fixture.id())
        );
        // A real IME commit reaches the session attached by semantic focus.
        fixture
            .t
            .platform()
            .deliver(flui_platform::PlatformInput::Ime(
                flui_platform::ImeEvent::Commit("😀".into()),
            ));
        assert_eq!(fixture.controller.borrow().text(), "unfocused😀");
        fixture.pump();
        fixture.changed.borrow_mut().clear();
        let before = fixture.probe.value().expect("live callback signal");
        for (index, text) in ["a😀e\u{301}", "", "next"].into_iter().enumerate() {
            fixture.set_text(text);
            assert_eq!(fixture.controller.borrow().text(), text);
            assert_eq!(
                fixture.tree().find(Role::TextInput).expect("field").value(),
                Some(text)
            );
            assert_eq!(
                fixture.probe.value(),
                Ok(before + u32::try_from(index + 1).expect("small table"))
            );
        }
        assert_eq!(*fixture.changed.borrow(), ["a😀e\u{301}", "", "next"]);
        fixture.set_text("next");
        assert_eq!(
            fixture.changed.borrow().len(),
            3,
            "unchanged value reports no edit"
        );
        fixture.t.finish();
    }

    #[test]
    pub(crate) fn native_actions_follow_the_replacement_controller_and_focus_node() {
        let mut fixture = Fixture::new();
        let id = fixture.id();
        let old = fixture.controller.borrow().clone();
        let old_node = Rc::clone(&fixture.node.borrow());
        let replacement = TextEditingController::with_text("replacement");
        let replacement_node = FocusNode::with_debug_label("replacement native field");
        *fixture.controller.borrow_mut() = replacement.clone();
        *fixture.node.borrow_mut() = Rc::clone(&replacement_node);
        fixture.rebuild();
        assert_eq!(fixture.id(), id, "a live field retains semantic identity");
        fixture.request(Action::Focus, id, None);
        fixture.request(
            Action::SetValue,
            id,
            Some(ActionData::Value("current😀".into())),
        );
        fixture.pump();
        assert!(replacement_node.has_primary_focus());
        assert!(!old_node.is_attached());
        assert_eq!(
            old.text(),
            "abc",
            "retired controller never receives the edit"
        );
        assert_eq!(replacement.text(), "current😀");
        assert_eq!(*fixture.changed.borrow(), ["current😀"]);
        assert_eq!(
            fixture.tree().find(Role::TextInput).expect("field").value(),
            Some("current😀")
        );
        let before = fixture.probe.value();
        fixture.request(Action::SetValue, id, None);
        fixture.pump();
        assert_eq!(
            replacement.text(),
            "current😀",
            "missing data does not erase the field"
        );
        assert_eq!(fixture.probe.value(), before);
        fixture.set_text("healthy");
        assert_eq!(replacement.text(), "healthy");
        fixture.t.finish();
    }

    #[test]
    pub(crate) fn disabled_unmounted_and_closed_fields_refuse_native_actions() {
        let mut fixture = Fixture::new();
        let id = fixture.id();
        let controller = fixture.controller.borrow().clone();
        fixture.enabled.set(false);
        fixture.rebuild();
        let before = fixture.probe.value();
        fixture.request(Action::Focus, id, None);
        fixture.request(
            Action::SetValue,
            id,
            Some(ActionData::Value("disabled".into())),
        );
        fixture.pump();
        assert_eq!(controller.text(), "abc");
        assert!(!fixture.node.borrow().has_primary_focus());
        assert_eq!(fixture.probe.value(), before);

        fixture.enabled.set(true);
        fixture.rebuild();
        fixture.request(Action::Focus, id, None);
        fixture.set_text("enabled");
        assert!(fixture.node.borrow().has_primary_focus());
        assert_eq!(controller.text(), "enabled");

        // The public node can become unfocusable independently of a rebuild.
        fixture.node.borrow().set_can_request_focus(false);
        let before = fixture.probe.value().expect("live edit signal");
        fixture.request(Action::Focus, id, None);
        fixture.set_text("unfocusable");
        assert_eq!(
            controller.text(),
            "unfocusable",
            "focus eligibility does not make an enabled document read-only"
        );
        assert_eq!(fixture.probe.value(), Ok(before + 1));
        assert_eq!(
            fixture.changed.borrow().last().map(String::as_str),
            Some("unfocusable")
        );
        assert!(
            !fixture.node.borrow().has_primary_focus(),
            "SetValue does not override focus eligibility"
        );
        // The callback signal rebuilt the parent, whose enabled view restores
        // its node's focus eligibility. Refresh only the field now: a public
        // selection notification rebuilds AnimatedBuilder without changing
        // text, reporting on_changed, or rebuilding the probe parent.
        fixture.node.borrow().set_can_request_focus(false);
        controller.set_caret_byte_offset(0);
        fixture.pump();
        assert_eq!(fixture.probe.value(), Ok(before + 1));
        assert!(!fixture.node.borrow().can_request_focus());
        let tree = fixture.tree();
        let field = tree.find(Role::TextInput).expect("live editable field");
        assert!(field.supports_action(Action::SetValue));
        assert!(
            !field.supports_action(Action::Focus),
            "the rebuilt field does not advertise ineligible focus"
        );
        fixture.node.borrow().set_can_request_focus(true);
        fixture.set_text("recovered");
        assert_eq!(controller.text(), "recovered");
        fixture.request(Action::Focus, fixture.id(), None);
        fixture.pump();
        assert!(fixture.node.borrow().has_primary_focus());

        fixture.shown.set(false);
        fixture.rebuild();
        assert!(fixture.tree().find_all(Role::TextInput).is_empty());
        fixture.request(Action::Focus, id, None);
        fixture.request(
            Action::SetValue,
            id,
            Some(ActionData::Value("unmounted".into())),
        );
        fixture.pump();
        assert_eq!(controller.text(), "recovered");
        fixture.shown.set(true);
        fixture.rebuild();
        let current = fixture.id();
        assert_ne!(current, id, "remount mints a new generational identity");
        fixture.request(
            Action::SetValue,
            id,
            Some(ActionData::Value("stale".into())),
        );
        fixture.set_text("remounted");
        assert_eq!(controller.text(), "remounted");
        let listener = fixture.t.platform().accessibility_listener();
        fixture.t.finish();
        listener(ActionRequest {
            action: Action::SetValue,
            target_tree: TreeId::ROOT,
            target_node: current,
            data: Some(ActionData::Value("closed".into())),
        });
        let mut independent = Fixture::new();
        independent.set_text("independent");
        assert_eq!(
            controller.text(),
            "remounted",
            "closed target never receives work"
        );
        assert_eq!(independent.controller.borrow().text(), "independent");
    }

    #[test]
    pub(crate) fn a_deferred_focus_change_preserves_the_semantic_edit_that_follows_it() {
        use flui_platform::text::store::{LockOutcome, project_ime_event};
        let controller = TextEditingController::new();
        let node = FocusNode::with_debug_label("deferred semantic edit");
        let make_unfocusable = Rc::clone(&node);
        let changes = Rc::new(RefCell::new(Vec::new()));
        let reported = Rc::clone(&changes);
        let mut harness = crate::common::harness::mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&node)).on_changed(
                move |_ctx, text| {
                    reported.borrow_mut().push(text.to_owned());
                    if text == "IME" {
                        make_unfocusable.set_can_request_focus(false);
                    }
                },
            ),
        );
        harness.enable_semantics();
        harness.tick();
        let id = harness
            .a11y_tree()
            .expect("semantics")
            .find(Role::TextInput)
            .expect("field")
            .id();
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: None,
            })
            .expect("semantic focus");
        assert_eq!(harness.active_ime_clients(), 1);
        let store = harness.active_text_store().expect("focused store");
        harness
            .post_frame_handle()
            .schedule(move |_| {
                assert_eq!(
                    project_ime_event(
                        &*store,
                        &flui_platform::ImeEvent::Commit("IME".into()),
                        drop
                    ),
                    Ok(LockOutcome::Deferred)
                );
                panic!("leave the accepted grant queued before its commit anchor");
            })
            .expect("post-frame lane");
        let failed = flui_foundation::panic::catch(|| harness.tick());
        assert!(failed.is_err());
        assert_eq!(controller.text(), "");
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::SetValue,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: Some(ActionData::Value("late".into())),
            })
            .expect("advertised setter");
        assert_eq!(
            controller.text(),
            "late",
            "the deferred callback changes focus eligibility, not document mutability"
        );
        assert!(!node.has_primary_focus());
        assert_eq!(
            *changes.borrow(),
            ["IME", "late"],
            "accepted grant is reported before the semantic edit"
        );
        node.set_can_request_focus(true);
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::SetValue,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: Some(ActionData::Value("healthy".into())),
            })
            .expect("next setter");
        assert_eq!(controller.text(), "healthy");
        assert_eq!(*changes.borrow(), ["IME", "late", "healthy"]);
    }

    #[test]
    pub(crate) fn re_adoption_before_queued_delivery_retires_the_old_field_authority() {
        let mut fixture = Fixture::new();
        let id = fixture.id();
        let old_controller = fixture.controller.borrow().clone();
        let node = Rc::clone(&fixture.node.borrow());
        let parent = node.parent().expect("field attached to its presentation");
        fixture.request(Action::Focus, id, None);
        fixture.request(
            Action::SetValue,
            id,
            Some(ActionData::Value("stale owner".into())),
        );
        let adopted = parent
            .adopt_node(&node)
            .expect("same-parent public takeover");
        assert!(node.is_attached() && node.can_request_focus());
        assert!(adopted.is_attached(), "new owner has a current attachment");
        fixture.pump();
        assert!(
            !node.has_primary_focus(),
            "old field cannot focus a node it no longer owns"
        );
        assert_eq!(old_controller.text(), "abc");
        assert!(
            fixture.changed.borrow().is_empty(),
            "refused edit has no callback"
        );

        fixture.shown.set(false);
        fixture.rebuild();
        assert!(
            adopted.is_attached(),
            "retired field does not detach the later owner"
        );
        let _ = adopted.detach();
        assert!(!node.is_attached());
        let current = TextEditingController::with_text("current");
        *fixture.controller.borrow_mut() = current.clone();
        *fixture.node.borrow_mut() = FocusNode::with_debug_label("current attachment owner");
        fixture.shown.set(true);
        fixture.rebuild();
        fixture.request(Action::Focus, fixture.id(), None);
        fixture.set_text("healthy current");
        assert!(fixture.node.borrow().has_primary_focus());
        assert_eq!(current.text(), "healthy current");
        assert_eq!(old_controller.text(), "abc");
        let mut independent = Fixture::new();
        independent.set_text("independent");
        assert_eq!(independent.controller.borrow().text(), "independent");
        independent.t.finish();
        fixture.t.finish();
    }

    #[test]
    pub(crate) fn re_adoption_during_a_deferred_grant_refuses_the_resumed_semantic_edit() {
        use flui_platform::text::store::{LockOutcome, project_ime_event};
        let controller = TextEditingController::new();
        let node = FocusNode::with_debug_label("grant takeover");
        let takeover_node = Rc::clone(&node);
        let authority = Rc::new(RefCell::new(None));
        let issued = Rc::clone(&authority);
        let changes = Rc::new(RefCell::new(Vec::new()));
        let reported = Rc::clone(&changes);
        let mut harness = crate::common::harness::mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&node)).on_changed(
                move |_ctx, text| {
                    reported.borrow_mut().push(text.to_owned());
                    if text == "IME" {
                        let parent = takeover_node.parent().expect("live parent during grant");
                        let attachment = parent
                            .adopt_node(&takeover_node)
                            .expect("grant callback takeover");
                        let previous = issued.replace(Some(attachment));
                        drop(previous);
                    }
                },
            ),
        );
        harness.enable_semantics();
        harness.tick();
        let id = harness
            .a11y_tree()
            .expect("semantics")
            .find(Role::TextInput)
            .expect("field")
            .id();
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: None,
            })
            .expect("initial field authority");
        let store = harness
            .active_text_store()
            .expect("semantic focus attached an IME session");
        harness
            .post_frame_handle()
            .schedule(move |_| {
                assert_eq!(
                    project_ime_event(
                        &*store,
                        &flui_platform::ImeEvent::Commit("IME".into()),
                        drop
                    ),
                    Ok(LockOutcome::Deferred)
                );
                panic!("leave an accepted grant queued before its commit anchor");
            })
            .expect("post-frame lane");
        let failed = flui_foundation::panic::catch(|| harness.tick());
        assert!(failed.is_err());
        assert_eq!(controller.text(), "");
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::SetValue,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: Some(ActionData::Value("late".into())),
            })
            .expect("setter still advertised before delivery");
        assert!(
            node.is_attached() && node.can_request_focus(),
            "takeover preserves node eligibility"
        );
        assert!(
            authority
                .borrow()
                .as_ref()
                .is_some_and(flui_interaction::focus::FocusAttachment::is_attached)
        );
        assert_eq!(
            controller.text(),
            "IME",
            "resumed setter cannot cross attachment takeover"
        );
        assert_eq!(*changes.borrow(), ["IME"]);
        harness.focus_manager().unfocus();
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: None,
            })
            .expect("old field still advertises focus");
        assert!(
            !node.has_primary_focus(),
            "lost attachment refuses subsequent focus too"
        );

        harness.swap_root(SizedBox::new(1.0, 1.0));
        let adopted = authority.borrow_mut().take().expect("later owner token");
        assert!(
            adopted.is_attached(),
            "old field disposal preserves later owner"
        );
        let _ = adopted.detach();
        let current = TextEditingController::new();
        let current_node = FocusNode::with_debug_label("healthy after grant takeover");
        harness.swap_root(EditableText::new(current.clone(), Rc::clone(&current_node)));
        let current_id = harness
            .a11y_tree()
            .expect("semantics")
            .find(Role::TextInput)
            .expect("new field")
            .id();
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: current_id,
                data: None,
            })
            .expect("new field focus");
        harness
            .invoke_semantics_action(ActionRequest {
                action: Action::SetValue,
                target_tree: TreeId::ROOT,
                target_node: current_id,
                data: Some(ActionData::Value("healthy".into())),
            })
            .expect("new field setter");
        assert!(current_node.has_primary_focus());
        assert_eq!(harness.active_ime_clients(), 1);
        assert_eq!(current.text(), "healthy");
        assert_eq!(
            controller.text(),
            "IME",
            "new field never edits the old document"
        );
    }

    impl Fixture {
        /// The published tree as a screen reader's adapter reads it.
        fn reader(&self) -> accesskit_consumer::Tree {
            accesskit_consumer::Tree::new(self.tree().raw().clone(), true)
        }

        fn select(&mut self, selection: accesskit::TextSelection) {
            self.request(
                Action::SetTextSelection,
                self.id(),
                Some(ActionData::SetTextSelection(selection)),
            );
            self.pump();
        }
    }

    /// The byte offset of the scalar at `usv` in `text`.
    fn byte_at(text: &str, usv: usize) -> usize {
        text.char_indices()
            .nth(usv)
            .map_or(text.len(), |(byte, _)| byte)
    }

    /// A screen reader moving by word stops where Ctrl+→ does: the field
    /// publishes the word starts its controller steps between.
    #[test]
    pub(crate) fn a_screen_reader_moves_by_word_where_the_caret_steps() {
        let text = "don't stop, café 42";
        let fixture = Fixture::with_field(text, false);
        let reader = fixture.reader();
        let field = reader
            .state()
            .node_by_tree_local_id(fixture.id(), TreeId::ROOT)
            .expect("the field is published");
        assert_eq!(field.document_range().text(), text);
        let mut read = Vec::new();
        let mut at = field.document_start();
        while !at.is_document_end() {
            at = at.forward_to_word_start();
            read.push(byte_at(text, at.to_global_usv_index()));
        }
        let controller = fixture.controller.borrow().clone();
        controller.set_caret_byte_offset(0);
        let mut stepped = Vec::new();
        while controller.caret_byte_offset() < text.len() {
            controller.move_caret_word_right();
            stepped.push(controller.caret_byte_offset());
        }
        assert_eq!(read, stepped);
    }

    /// An empty field still publishes a caret, and text a screen reader puts
    /// in place of the selection lands at it through the keyboard's edit
    /// path, `on_changed` included; a selection it sets is the controller's.
    #[test]
    pub(crate) fn a_screen_reader_types_into_an_empty_field_and_selects_in_it() {
        let mut fixture = Fixture::with_field("", false);
        {
            let reader = fixture.reader();
            let field = reader
                .state()
                .node_by_tree_local_id(fixture.id(), TreeId::ROOT)
                .expect("the field is published");
            assert!(field.supports_text_ranges(), "an empty field has a run");
            let caret = field
                .text_selection_focus()
                .expect("an empty field has a caret");
            assert_eq!(caret.to_global_usv_index(), 0);
        }
        fixture.request(
            Action::ReplaceSelectedText,
            fixture.id(),
            Some(ActionData::Value("héllo".into())),
        );
        fixture.pump();
        assert_eq!(fixture.controller.borrow().text(), "héllo");
        assert_eq!(*fixture.changed.borrow(), ["héllo"]);
        let selection = {
            let reader = fixture.reader();
            let field = reader
                .state()
                .node_by_tree_local_id(fixture.id(), TreeId::ROOT)
                .expect("the field is published");
            assert_eq!(
                field
                    .text_selection_focus()
                    .expect("a caret")
                    .to_global_usv_index(),
                5,
                "the caret follows the inserted text"
            );
            let mut range = field.document_range();
            let start = field.document_start();
            range.set_start(start.forward_to_character_end());
            range.set_end(start.forward_to_character_end().forward_to_character_end());
            range.to_text_selection()
        };
        fixture.select(selection);
        assert_eq!(
            fixture.controller.borrow().selection(),
            1..3,
            "the é, in bytes"
        );
        assert_eq!(fixture.changed.borrow().len(), 1, "a selection is no edit");
        fixture.t.finish();
    }

    /// NVDA takes the caret in one call and moves the range it got in the next. An edit published
    /// between the two leaves the range standing in the line it was taken in; were it gone, NVDA
    /// would get an error and say nothing of the letter erased.
    #[test]
    pub(crate) fn a_position_a_screen_reader_holds_outlives_an_edit() {
        let mut fixture = Fixture::with_field("Ada", false);
        let controller = fixture.controller.borrow().clone();
        controller.set_caret_byte_offset(2);
        fixture.pump();
        let id = fixture.id();
        let caret = |reader: &accesskit_consumer::Tree| {
            reader
                .state()
                .node_by_tree_local_id(id, TreeId::ROOT)
                .expect("the field is published")
                .text_selection()
                .expect("the field has a caret")
                .downgrade()
        };
        let held = caret(&fixture.reader());

        for (edit, text) in [
            (TextEditingController::backspace as fn(&_), "Aa"),
            (
                |controller: &TextEditingController| controller.insert_str("nn"),
                "Anna",
            ),
        ] {
            edit(&controller);
            fixture.pump();
            let reader = fixture.reader();
            let still = held
                .upgrade(reader.state())
                .unwrap_or_else(|| panic!("the range is gone once the text is {text:?}"));
            assert_eq!(still.node().document_range().text(), text);
            assert_eq!(still.start().to_global_usv_index(), 2);
            assert_ne!(
                caret(&reader),
                held,
                "the caret moved from where it was held"
            );
        }
        fixture.t.finish();
    }

    /// A cluster longer than a run's character may hold and a line longer
    /// than a run may hold are cut, and the field still reads whole.
    #[test]
    pub(crate) fn a_long_cluster_and_a_long_line_read_whole() {
        let text = format!("e{}{}", "\u{301}".repeat(150), "a".repeat(300));
        let fixture = Fixture::with_field(&text, false);
        let reader = fixture.reader();
        let field = reader
            .state()
            .node_by_tree_local_id(fixture.id(), TreeId::ROOT)
            .expect("the field is published");
        assert_eq!(field.document_range().text(), text);
        let runs = fixture.tree().find_all(Role::TextRun).len();
        assert!(runs >= 2, "302 characters take two runs, found {runs}");
    }
    /// A field that hides its input publishes the mask alone, and a selection
    /// made on the mask selects the characters behind it.
    #[test]
    pub(crate) fn a_password_field_publishes_only_its_mask() {
        let mut fixture = Fixture::with_field("ñx", true);
        let selection = {
            let reader = fixture.reader();
            let field = reader
                .state()
                .node_by_tree_local_id(fixture.id(), TreeId::ROOT)
                .expect("the field is published");
            assert_eq!(field.document_range().text(), "\u{2022}\u{2022}");
            let mut range = field.document_range();
            range.set_start(field.document_start().forward_to_character_end());
            range.to_text_selection()
        };
        assert!(
            fixture
                .tree()
                .nodes()
                .filter_map(|node| node.value())
                .all(|value| !value.contains('ñ') && !value.contains('x')),
            "no node carries the source"
        );
        fixture.select(selection);
        assert_eq!(
            fixture.controller.borrow().selection(),
            2..3,
            "the x, in source bytes"
        );
        fixture.t.finish();
    }
}

// ------------------------------------------------------------------
// IME integration
//
// `mount_with_ime` installs a `TextInputHandle` tied to a harness-owned
// `TextInputOwner`. Application tests separately cover a real
// presentation-owned platform capability. These tests dispatch through
// the SAME owner the field attaches to, matching production routing after
// the platform event has been demultiplexed to its presentation.
// ------------------------------------------------------------------

fn dispatch_ime(harness: &crate::common::harness::Harness, event: &flui_platform::ImeEvent) {
    harness.dispatch_ime(event);
}

fn character_key_event(ch: char) -> KeyEvent {
    KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::character(ch.to_string()),
        Code::KeyA,
        EventTime::from_nanos(0),
    )
}

/// A normal post-mount focus edge attaches one IME client and routes
/// composition to this field's controller.
#[test]
pub(crate) fn focus_gain_attaches_an_ime_client_and_routes_preedit_to_the_controller() {
    let controller = TextEditingController::new();
    let focus_node = FocusNode::with_debug_label("IME focus gain");
    let harness = crate::common::harness::mount_with_ime(EditableText::new(
        controller.clone(),
        Rc::clone(&focus_node),
    ));

    let _ = focus_node.request_focus();
    assert_eq!(
        harness.active_ime_clients(),
        1,
        "focus gain must attach an IME client"
    );

    dispatch_ime(
        &harness,
        &flui_platform::ImeEvent::Preedit {
            text: "ni".to_string(),
            cursor: Some((0, 2)),
        },
    );

    assert_eq!(controller.text(), "ni");
    assert_eq!(controller.composing_range(), Some(0..2));
}

// ------------------------------------------------------------------
// IME cursor-area tracking (ADR-0030)
//
// `CursorAreaLoop`'s `PostFrameHandle::schedule` call
// addresses the harness's lane directly (a `Weak` pointer, minted once
// by the UI runtime when it builds the presentation) — it does not need `enter_owner_scope`
// active to succeed, only the lane and its scheduler to still be alive.
// These tests still wrap focusing/blurring in `harness.
// enter_owner_scope(...)` for parity with production's `ui_runtime.enter`
// shape, but that wrapping is no longer load-bearing for the loop
// itself; a focus change dispatched outside it starts the loop exactly
// the same way. A focus change with the harness's binding already
// dropped would still attach/detach the IME client correctly (that part
// needs no lane at all), it would just never start the loop — the
// `PostFrameScheduleError::Closed` path `CursorAreaLoop::schedule`
// warns on rather than panicking over.
//
// Transient-`None` resilience (a fully in-place red-check for "skip
// the send, keep the loop alive" — one of `CursorAreaLoop::fire`'s
// two branches) is not constructed here: forcing `global_caret_rect`
// to observe the inner anchor mid-unmount deterministically would
// require reaching into the pipeline mid-rebuild, which this
// harness has no cheap hook for. The branch itself is exercised
// structurally by every test below during the ordinary frame in which
// the tree is *not* yet built (`mount_with_ime`'s own initial
// attach), and its shape (`if let Some(rect) = ... { send } ;
// self.schedule()` — the reschedule is unconditional, not gated on
// the `Some` arm) is the same one line the `loop_stops_sending_after_*`
// tests below would fail to distinguish from a real stop if it were
// wrong.
// ------------------------------------------------------------------

// ------------------------------------------------------------------
// Composing-region underline + hidden caret (ADR-0030)
// ------------------------------------------------------------------

/// Runs `f` against the mounted field's single `RenderEditable`, found
/// by downcasting the one render object this widget mounts.
fn with_render_editable<T>(
    harness: &crate::common::harness::Harness,
    f: impl FnOnce(&RenderEditable) -> T,
) -> Option<T> {
    let owner = harness.pipeline_owner();
    owner.with(|owner| {
        let tree = owner.render_tree();
        let mut f = Some(f);
        for (_, node) in tree.iter() {
            let editable = node
                .as_box()
                .and_then(|b| b.render_object().downcast_ref::<RenderEditable>()); // test-only reach to the one concrete render object type this widget mounts, through the storage layer's `&dyn RenderObject<BoxProtocol>` erasure — same sanctioned boundary as `CursorAreaLoop::global_caret_rect` above.
            if let Some(editable) = editable {
                return f.take().map(|f| f(editable));
            }
        }
        None
    })
}

/// A tap the gesture arena gives the focused field asks the host for the
/// soft keyboard, so one the user put away returns; a drag that starts on
/// the field, which a tap recogniser loses past its slop, asks nothing.
///
/// Red-check: drop the field's `on_tap_up` request, and the tap asks the
/// host nothing.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -detector = detector.on_tap_up(move |_ctx, _details| keyboard.run());
/// ```
#[test]
pub(crate) fn a_tap_on_the_focused_field_asks_for_the_keyboard() {
    use flui_testing::text_store_host::StoreHostCall;
    use std::time::Duration;

    let asked = |harness: &crate::common::harness::Harness| {
        harness
            .store_host_calls()
            .iter()
            .filter(|call| **call == StoreHostCall::ShowKeyboard)
            .count()
    };
    let controller = TextEditingController::with_text("hello");
    let node = FocusNode::with_debug_label("tapped field");
    let mut harness =
        crate::common::harness::mount_with_ime(EditableText::new(controller, Rc::clone(&node)));
    let _ = node.request_focus();
    harness.tick();
    assert_eq!(asked(&harness), 0, "focus alone asks nothing more");

    harness.dispatch_pointer_down(10.0, 5.0);
    harness.dispatch_pointer_up(10.0, 5.0);
    // The tap waits out the double-tap window before it is the field's.
    harness.pump_for(Duration::from_millis(500));
    assert_eq!(asked(&harness), 1, "a tap on the focused field");

    harness.dispatch_pointer_down(10.0, 5.0);
    harness.dispatch_pointer_move(200.0, 5.0);
    harness.dispatch_pointer_up(200.0, 5.0);
    harness.pump_for(Duration::from_millis(500));
    assert_eq!(asked(&harness), 1, "a drag from the field is no tap");
}

/// A field's whole bounds, which a host hit-tests a tap or a pen against and
/// hands the input method as the editor's area, are the box the field was
/// given: with no text to cover it, and with text that runs past it, which
/// is clipped there and must not draw a tap beside the field into it.
#[test]
pub(crate) fn a_fields_bounds_are_its_box() {
    use flui_view::ViewExt;
    use flui_widgets::SizedBox;

    let bounds_of = |text: &str| {
        let controller = TextEditingController::with_text(text);
        let focus = FocusNode::with_debug_label("bounded field");
        let mut harness = crate::common::harness::mount_with_ime(
            SizedBox::new(240.0, 40.0)
                .child(EditableText::new(controller, Rc::clone(&focus)))
                .boxed(),
        );
        let _ = focus.request_focus();
        harness.tick();
        let store = harness.active_text_store().expect("focused input store");
        store
            .read_now(|session| session.document_bounds())
            .expect("a free store reads at once")
            .expect("a laid out field has bounds")
    };
    let empty = bounds_of("");
    assert!(
        (empty.size.width - 240.0).abs() < 0.5 && empty.size.height >= 16.0,
        "an empty field's bounds are its box, not its caret: {empty:?}"
    );
    let long = bounds_of(&"m".repeat(200));
    assert!(
        (long.size.width - 240.0).abs() < 0.5
            && long.size.height <= 40.5
            && long.origin.x.abs() < 0.5,
        "text past the box widens no bounds: {long:?}"
    );
}

/// Glyph geometry and the caret must use the same updated text sizing.
#[test]
pub(crate) fn inherited_text_sizing_updates_editable_glyphs_and_caret() {
    use flui_painting::typography::TextStyle;
    use flui_view::ViewExt;
    use flui_view::environment::{MediaQuery, MediaQueryData};

    let controller = TextEditingController::with_text("mmmm");
    let focus = FocusNode::with_debug_label("text sizing");
    let field = |scale| {
        MediaQuery::new(
            MediaQueryData {
                text_sizing: flui_painting::TextSizing::linear(scale).expect("valid test policy"),
                ..MediaQueryData::default()
            },
            crate::media_query_fields::StaticChild {
                inner: EditableText::new(controller.clone(), Rc::clone(&focus))
                    .text_style(TextStyle::default().with_font_size(16.0))
                    .boxed(),
            },
        )
    };
    let geometry = |harness: &crate::common::harness::Harness| {
        use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};

        let result = with_render_editable(harness, |render| {
            (
                render.local_rect_for_range(0..4).expect("laid out glyphs"),
                render.local_rect_for_range(4..4).expect("laid out caret"),
            )
        })
        .expect("mounted editable");
        let store = harness.active_text_store().expect("focused input store");
        let ime = store
            .read_now(|session| session.rect_for_range(Utf16Range::collapsed(Utf16Offset::new(4))))
            .expect("a free store reads at once")
            .expect("actual IME caret geometry")
            .bounds;
        assert!(
            (ime.size.height - result.1.height()).abs() < 0.001,
            "IME and painted caret use the same text sizing"
        );
        result
    };
    let mut harness = crate::common::harness::mount_with_ime(field(2.0));
    let _ = focus.request_focus();
    harness.tick();
    let initially_enlarged = geometry(&harness);
    harness.swap_root(field(1.0));
    let original = geometry(&harness);
    harness.swap_root(field(2.0));
    let enlarged = geometry(&harness);
    assert_eq!(
        enlarged, initially_enlarged,
        "mount and update resolve the same sizing"
    );
    assert!(
        enlarged.0.size().width > original.0.size().width * 1.5
            && enlarged.0.size().height > original.0.size().height * 1.5
            && enlarged.1.origin().x > original.1.origin().x * 1.5
            && enlarged.1.height() > original.1.height() * 1.5,
        "editable glyphs and the end caret must follow text sizing: original={original:?}, enlarged={enlarged:?}"
    );
    harness.swap_root(field(1.0));
    assert_eq!(geometry(&harness), original);

    use flui_foundation::{TextScaleProfile, TextSize, TextSizeRequest};
    use flui_painting::TextSizing;
    let exact = |answer| {
        TextSizing::exact([(
            TextSizeRequest {
                size: TextSize::try_new(16.0).expect("authored size"),
                profile: TextScaleProfile::Body,
            },
            TextSize::try_new(answer).expect("resolved size"),
        )])
        .expect("one exact answer")
    };
    let policy_field = |text_sizing| {
        MediaQuery::new(
            MediaQueryData {
                text_sizing,
                ..MediaQueryData::default()
            },
            crate::media_query_fields::StaticChild {
                inner: EditableText::new(controller.clone(), Rc::clone(&focus))
                    .text_style(TextStyle::default().with_font_size(16.0))
                    .boxed(),
            },
        )
    };
    for (policy, ratio) in [
        (exact(24.0), 1.5),
        (exact(40.0), 2.5),
        (TextSizing::fixed(), 1.0),
    ] {
        harness.swap_root(policy_field(policy));
        let resolved = geometry(&harness);
        assert!(
            (resolved.1.height() - original.1.height() * ratio).abs() < 0.001,
            "exact and removed policies resize the actual caret"
        );
        assert!(
            (resolved.1.origin().x - original.1.origin().x * ratio).abs() < 0.02,
            "IME insertion position follows resolved glyph advances"
        );
    }
    assert_eq!(controller.text(), "mmmm");
    assert_eq!(controller.caret_byte_offset(), 4);

    // Both the primitive and its decorated consumer retain an explicit
    // logical height, but derive the default from actual (also empty) text.
    for (raw, text, font_size) in [
        (false, "", 16.0),
        (false, "mmmm", 32.0),
        (true, "", 14.0),
        (true, "mmmm", 14.0),
    ] {
        let controller = TextEditingController::with_text(text);
        let focus = FocusNode::with_debug_label("caret sizing case");
        let field = |scale, height: Option<f64>| {
            let inner = if raw {
                let mut view = flui_widgets::RawTextField::new(controller.clone());
                if let Some(height) = height {
                    view = view.caret_height(height);
                }
                view.boxed()
            } else {
                let mut view = EditableText::new(controller.clone(), Rc::clone(&focus))
                    .text_style(TextStyle::default().with_font_size(font_size));
                if let Some(height) = height {
                    view = view.caret_height(height);
                }
                view.boxed()
            };
            MediaQuery::new(
                MediaQueryData {
                    text_sizing: flui_painting::TextSizing::linear(scale)
                        .expect("valid test policy"),
                    ..MediaQueryData::default()
                },
                inner,
            )
        };
        let height = |harness: &crate::common::harness::Harness| {
            with_render_editable(harness, |render| {
                let painted = render.caret_local_rect();
                let ime = render
                    .local_rect_for_range(text.len()..text.len())
                    .expect("caret geometry");
                assert_eq!(painted.height(), ime.height());
                painted.height()
            })
            .expect("editable")
        };
        let mut harness = crate::common::harness::mount(field(1.0, None));
        let original = height(&harness);
        assert!(original.is_finite() && original > 0.0);
        harness.swap_root(field(2.0, None));
        assert!((height(&harness) - original * 2.0).abs() < 0.001);
        for scale in [2.0, 1.0] {
            harness.swap_root(field(scale, Some(18.0)));
            assert_eq!(height(&harness), 18.0, "explicit override remains logical");
        }
        harness.swap_root(field(1.0, None));
        assert_eq!(
            height(&harness),
            original,
            "removing override restores line metrics"
        );
    }
}

/// An obscured field's real characters never reach the render object.
///
/// This is the criterion — "obscured text never leaks through paint,
/// semantics, or diagnostics" — asserted where it is decidable. The
/// substitution happens at the one point the controller's text becomes
/// the render view's, so `RenderEditable::plain_text` is downstream of it
/// and so is everything below: the `TextPainter`, the layer tree, and
/// every diagnostic that renders the tree. Redacting at each of those
/// instead would leave the next one to be remembered.
///
/// The assertion is on the ABSENCE of the plaintext, not merely on the
/// presence of bullets: a mask built beside a still-forwarded original
/// would satisfy the second and fail this.
#[test]
pub(crate) fn an_obscured_field_never_hands_its_real_text_to_the_render_object() {
    let controller = TextEditingController::with_text("hunter2");
    let focus_node = FocusNode::with_debug_label("obscured field");
    let mut t = Tester::mount(named_field(
        EditableText::new(controller, Rc::clone(&focus_node)).obscure_text(true),
    ));

    let (_, painted) = t
        .frame()
        .read_all::<RenderEditable, String>(|editable| editable.plain_text().to_string())
        .into_iter()
        .next()
        .expect("a mounted EditableText always has a RenderEditable");

    assert_eq!(
        painted, "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}",
        "seven source characters must reach the render object as seven \
             bullets, got {painted:?}"
    );
    assert!(
        !painted.contains("hunter") && !painted.contains('h') && !painted.contains('2'),
        "no fragment of the plaintext may reach the render object, got \
             {painted:?}"
    );
    t.finish();
}

/// Every widget of a password field prints its controller, and none of them, nor the controller
/// alone, prints what was typed, its length or its selection.
#[test]
pub(crate) fn no_debug_output_of_a_field_holds_what_was_typed() {
    use flui_widgets::{RawTextField, RawTextFormField};

    let controller = TextEditingController::with_text("hunter2");
    controller.set_selection(1, 6);
    let of_another = TextEditingController::with_text("no");
    assert_eq!(format!("{controller:?}"), format!("{of_another:?}"));

    let printed: [&dyn std::fmt::Debug; 5] = [
        &controller,
        &EditableText::new(controller.clone(), FocusNode::with_debug_label("password"))
            .obscure_text(true),
        &RawTextField::new(controller.clone()).obscure_text(true),
        &RawTextFormField::new(controller.clone()).obscure_text(true),
        &RawTextFormField::with_initial_value("hunter2").obscure_text(true),
    ];
    for value in printed {
        for text in [format!("{value:?}"), format!("{value:#?}")] {
            assert!(!text.contains("hunter2"), "{text}");
        }
    }
}

/// A tap places the caret where it landed.
///
/// The x is chosen from the field's own geometry rather than guessed: the
/// caret rect after the tap is compared against the caret rect the same
/// offset produces when set programmatically, so the assertion does not
/// depend on this host's font metrics.
///
/// Red-check: leave the caret unmoved in the press, and it stays at the end,
/// where `with_text` left it.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -ctrl.move_caret_to(to, false);
/// ```
#[test]
pub(crate) fn a_tap_places_the_caret_where_it_landed() {
    let controller = TextEditingController::with_text("hello world");
    let focus_node = FocusNode::with_debug_label("tapped field");
    let mut t = Tester::mount(named_field(EditableText::new(
        controller.clone(),
        Rc::clone(&focus_node),
    )));
    assert_eq!(
        controller.caret_byte_offset(),
        11,
        "precondition: the caret starts at the end"
    );

    let mouse = HeldPointer::mouse();
    let at = field_point(&mut t, 1.0, 5.0);
    mouse.press(&mut t, at);

    assert_eq!(
        controller.caret_byte_offset(),
        0,
        "a tap at the left edge belongs before the first character"
    );
    assert!(!controller.has_selection(), "a tap collapses");
    mouse.release(&mut t);
    t.finish();
}

/// A field measures and hit-tests the glyphs of the current system text scale.
///
/// Its intrinsics follow the laid-out line under every scale. A tap at the
/// same point, 1.4 scaled glyphs in, is one glyph in at twice the size and
/// 2.8 glyphs in at the authored size, so a tap resolved against stale
/// geometry lands on the wrong boundary in either direction.
#[test]
pub(crate) fn a_field_measures_and_hit_tests_the_current_text_scale() {
    use flui_painting::typography::TextStyle;
    use flui_platform::SystemPreferences;
    use flui_rendering::storage::IntrinsicDimension;
    use std::time::Duration;

    let controller = TextEditingController::with_text("mmmm");
    let focus_node = FocusNode::with_debug_label("scaled field");
    let mut harness = crate::common::harness::mount_with_ime(
        EditableText::new(controller.clone(), Rc::clone(&focus_node))
            .text_style(TextStyle::default().with_font_size(16.0)),
    );
    // The laid-out glyphs, and the width the field's intrinsics add to them
    // for the caret.
    let measure = |harness: &crate::common::harness::Harness| {
        let glyphs = with_render_editable(harness, |render| {
            render.local_rect_for_range(0..4).expect("laid out glyphs")
        })
        .expect("mounted editable");
        let (width, height) = harness.pipeline_owner().with_mut(|owner| {
            let id = owner
                .render_tree()
                .iter()
                .find_map(|(id, node)| {
                    node.as_box()
                        .and_then(|b| b.render_object().downcast_ref::<RenderEditable>())
                        .map(|_| id)
                })
                .expect("mounted editable");
            let mut query = |dimension| {
                owner
                    .box_intrinsic_dimension(id, dimension, f64::INFINITY)
                    .expect("editable intrinsics")
            };
            (
                query(IntrinsicDimension::MaxWidth),
                query(IntrinsicDimension::MinHeight),
            )
        });
        assert!(
            (height - glyphs.height()).abs() < 0.01,
            "the intrinsic height is the laid-out line: height={height}, glyphs={glyphs:?}"
        );
        (glyphs, width - glyphs.width())
    };
    let (unscaled, caret_margin) = measure(&harness);
    harness.set_system_preferences(
        SystemPreferences::default()
            .with_text_scale(2.0)
            .expect("supported scale"),
    );
    harness.tick();
    let (glyphs, _) = measure(&harness);
    assert!(
        glyphs.width() > unscaled.width() * 1.9,
        "precondition: the scale reached the field: unscaled={unscaled:?}, scaled={glyphs:?}"
    );
    // Half the authored line height is inside the field at either size.
    let (x, y) = (glyphs.width() * 0.35, unscaled.height() / 2.0);

    for (preferences, expected) in [
        (None, 1),
        (Some(SystemPreferences::default()), 3),
        (
            Some(
                SystemPreferences::default()
                    .with_text_scale(2.0)
                    .expect("supported scale"),
            ),
            1,
        ),
    ] {
        if let Some(preferences) = preferences {
            harness.set_system_preferences(preferences);
            harness.tick();
        }
        let (_, margin) = measure(&harness);
        assert!(
            (margin - caret_margin).abs() < 0.01,
            "the intrinsic width is the laid-out glyphs plus the caret"
        );
        harness.dispatch_pointer_down(x, y);
        harness.dispatch_pointer_up(x, y);
        assert_eq!(
            controller.caret_byte_offset(),
            expected,
            "a tap at {x} resolves against the current glyphs"
        );
        // Past the double-tap window, so the next tap places a caret again.
        harness.pump_for(Duration::from_secs(1));
    }
}

/// A pointer-down on a composing field and a paste into one commit the
/// composition before they act, keeping its text, through the window's
/// input-method host (ADR-0142 item 4): the caret lands where the tap did,
/// and the clipboard's text lands after the committed text.
///
/// The window commits at every press before the field hears of it, and the
/// field's pointer-down commits again, so neither alone breaks the press half.
///
/// Red-check: drop the commit from the paste action (a paste is refused while
/// composing).
/// ```diff
/// src/text/editable_text/clipboard.rs
/// -self.commit.run(&mut calls);
/// ```
#[test]
pub(crate) fn a_pointer_down_and_a_paste_commit_the_composition_first() {
    use flui_testing::text_store_host::StoreHostCall;

    fn composing(text: &str) -> (crate::common::harness::Harness, TextEditingController) {
        let controller = TextEditingController::with_text(text);
        let node = FocusNode::with_debug_label("composing field");
        let mut harness = crate::common::harness::mount_with_ime(EditableText::new(
            controller.clone(),
            Rc::clone(&node),
        ));
        let _ = node.request_focus();
        harness.tick();
        harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
            text: "東京".to_owned(),
            cursor: Some(("東京".len(), "東京".len())),
        });
        assert!(controller.is_composing(), "precondition: composing");
        (harness, controller)
    }
    let committed = |harness: &crate::common::harness::Harness| {
        harness
            .store_host_calls()
            .contains(&StoreHostCall::CompleteComposition)
    };

    let (harness, controller) = composing("ab");
    harness.dispatch_pointer_down(1.0, 5.0);
    assert!(committed(&harness), "pointer: the host is asked first");
    assert!(
        !controller.is_composing(),
        "pointer: the composition is committed"
    );
    assert_eq!(controller.text(), "ab東京", "pointer: keeping its text");
    assert_eq!(
        controller.caret_byte_offset(),
        0,
        "pointer: then the caret moves"
    );

    let (mut harness, controller) = composing("ab");
    harness.clipboard().set_text("!");
    assert!(
        harness
            .focus_manager()
            .dispatch_key_event(
                &KeyEvent::new(
                    KeyState::Down(KeyPress::First),
                    Key::character("v"),
                    Code::KeyV,
                    EventTime::from_nanos(0)
                )
                .with_modifiers(Modifiers::CONTROL)
            )
            .is_handled(),
        "paste: the chord is consumed while composing"
    );
    assert!(committed(&harness), "paste: the host is asked first");
    assert!(
        !controller.is_composing(),
        "paste: the composition is committed"
    );
    harness.tick();
    assert_eq!(
        controller.text(),
        "ab東京!",
        "paste: lands after the committed text"
    );
}

/// A program that selects takes the caret back from the input method that
/// hid it, though the selection is where it was, and the field shows it.
#[test]
pub(crate) fn a_selection_set_while_composing_shows_the_caret_the_input_method_hid() {
    let controller = TextEditingController::with_text("ab");
    let node = FocusNode::with_debug_label("composing field");
    let mut harness = crate::common::harness::mount_with_ime(EditableText::new(
        controller.clone(),
        Rc::clone(&node),
    ));
    let _ = node.request_focus();
    harness.tick();
    harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
        text: "東京".to_owned(),
        cursor: None,
    });
    assert!(controller.caret_hidden_by_ime());
    let heard = Rc::new(std::cell::Cell::new(0));
    let hears = Rc::clone(&heard);
    let listener = flui_foundation::Listenable::listen(
        &controller,
        Rc::new(move || hears.set(hears.get() + 1)),
    );
    let caret = controller.caret_byte_offset();
    controller.set_selection(caret, caret);
    assert!(!controller.caret_hidden_by_ime() && controller.is_composing());
    assert_eq!(heard.get(), 1, "the field hears of it");
    listener.detach();
}

/// Focus moving from a composing field to another commits the composition,
/// whichever field mounted first, on a pull and on a push window: the
/// composing controller keeps its text and no composing range, and typing
/// into it works once it is focused again (ADR-0142 item 4). The focus
/// manager tells the fields in mount order, so when the destination mounted
/// first it attaches before the source hears of its blur, and the source's
/// own completion then carries a stale token.
///
/// Red-check: drop the outgoing commit from `TextInputOwner::attach`, both
/// the one in place and the one queued for a pull host: the earlier-destination
/// rows keep the composing range and the typed character is refused.
/// ```diff
/// /crates/flui-interaction/src/text_input/mod.rs
/// -self.complete_in_place(store, &mut calls);
/// -// The outgoing store's commit may have closed the owner.
/// +// The outgoing store's commit may have closed the owner.
/// @@
/// -.push_back(HostOp::Complete(Rc::clone(&replaced.client.store)));
/// +.push_back(HostOp::Left(Rc::clone(&replaced.client.store)));
/// ```
#[test]
pub(crate) fn moving_focus_off_a_composing_field_commits_it_in_either_mount_order() {
    use crate::common::harness::{Harness, mount_with_ime, mount_with_push_ime};

    fn run(pull: bool, compose_in_later: bool) {
        let controllers = [
            TextEditingController::with_text("ab"),
            TextEditingController::with_text("cd"),
        ];
        let nodes = [
            FocusNode::with_debug_label("earlier field"),
            FocusNode::with_debug_label("later field"),
        ];
        let fields = flui_widgets::Column::new((
            EditableText::new(controllers[0].clone(), Rc::clone(&nodes[0])),
            EditableText::new(controllers[1].clone(), Rc::clone(&nodes[1])),
        ));
        let mut harness: Harness = if pull {
            mount_with_ime(fields)
        } else {
            mount_with_push_ime(fields)
        };
        let (source, destination) = if compose_in_later { (1, 0) } else { (0, 1) };
        let _ = nodes[source].request_focus();
        harness.tick();
        harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
            text: "東京".to_owned(),
            cursor: Some(("東京".len(), "東京".len())),
        });
        let composing = &controllers[source];
        assert!(composing.is_composing(), "precondition: composing");

        let _ = nodes[destination].request_focus();
        harness.tick();
        assert!(
            !composing.is_composing(),
            "the blurred field's composition is committed"
        );
        let committed = format!("{}東京", if source == 0 { "ab" } else { "cd" });
        assert_eq!(composing.text(), committed, "keeping its text");

        let _ = nodes[source].request_focus();
        harness.tick();
        assert!(
            harness
                .focus_manager()
                .dispatch_key_event(&character_key_event('x'))
                .is_handled()
        );
        harness.tick();
        assert_eq!(
            composing.text(),
            format!("{committed}x"),
            "typing into the refocused field works"
        );
    }

    crate::common::cases::run_cases(
        "focus off a composing field",
        &[
            ("pull, later to earlier", (|| run(true, true)) as fn()),
            ("pull, earlier to later", || run(true, false)),
            ("push, later to earlier", || run(false, true)),
            ("push, earlier to later", || run(false, false)),
        ],
    );
}

/// A press reentered from the commit it runs (the commit's `on_changed`
/// dispatching another press) finds the outer press's contact already
/// recorded: the nested one is refused and moves nothing, and the outer one
/// places the caret.
///
/// Red-check: let the window route pointer input sent from the commit of its
/// own press (the nested press reaches the field and moves the caret).
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/input.rs
/// -if pointer && self.press_commit.get() == Some(target_id) {
/// +if false {
/// ```
#[test]
pub(crate) fn a_press_reentered_by_its_commit_is_not_a_second_contact() {
    use std::cell::{Cell, RefCell};
    type Slot = Rc<RefCell<Option<&'static crate::common::harness::Harness>>>;
    let controller = TextEditingController::with_text("ab");
    let node = FocusNode::with_debug_label("reentered press");
    let slot: Slot = Rc::default();
    let seen = Rc::new(Cell::new(None));
    let (nested, observed, read) = (Rc::clone(&slot), Rc::clone(&seen), controller.clone());
    let mut harness = crate::common::harness::mount_with_ime(
        EditableText::new(controller.clone(), Rc::clone(&node)).on_changed(move |_ctx, _text| {
            let harness = nested.borrow_mut().take();
            if let Some(harness) = harness {
                harness.dispatch_pointer_down(400.0, 5.0);
                observed.set(Some(read.caret_byte_offset()));
            }
        }),
    );
    let _ = node.request_focus();
    harness.tick();
    harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
        text: "東京".to_owned(),
        cursor: Some(("東京".len(), "東京".len())),
    });
    assert!(controller.is_composing(), "precondition: composing");
    let harness: &'static _ = Box::leak(Box::new(harness));
    slot.replace(Some(harness));

    harness.dispatch_pointer_down(1.0, 5.0);
    let committed = "ab東京".len();
    assert_eq!(
        seen.get(),
        Some(committed),
        "the nested press moved nothing (the commit left the caret after the text)"
    );
    assert_eq!(
        controller.caret_byte_offset(),
        0,
        "the outer press placed the caret where it landed"
    );
}

/// A drag selects from where it started to where the pointer is, and the
/// caret follows the pointer rather than the lower end.
///
/// Red-check: drop the `select_to` of the pointer-move handler, and the
/// selection stays collapsed at the down position.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -self.select(drag.unit, anchor.0, end);
/// ```
#[test]
pub(crate) fn a_drag_selects_from_its_start_to_the_pointer() {
    let controller = TextEditingController::with_text("hello world");
    let focus_node = FocusNode::with_debug_label("dragged field");
    let mut t = Tester::mount(named_field(EditableText::new(
        controller.clone(),
        Rc::clone(&focus_node),
    )));

    let mouse = HeldPointer::mouse();
    let start = field_point(&mut t, 1.0, 5.0);
    mouse.press(&mut t, start);
    let from = controller.caret_byte_offset();
    let end = field_point(&mut t, 400.0, 5.0);
    mouse.move_to(&mut t, end);

    let selection = controller.selection();
    assert_eq!(
        selection.start, from,
        "the anchor stays where the drag began"
    );
    assert!(
        selection.end > from,
        "dragging right must extend the selection, got {selection:?}"
    );
    assert_eq!(
        controller.caret_byte_offset(),
        selection.end,
        "the caret follows the pointer, not the lower end"
    );
    mouse.release(&mut t);
    t.finish();
}

/// A double-tap selects the whole word under it — the composition
/// `EditableTextState::wrap_double_tap_word_select` adds around
/// `install_pointer_handlers`'s plain tap-places-caret behavior. The
/// first tap alone still just collapses (`Listener` never waits for
/// the arena); the second tap's own DOWN then widens that caret into
/// the enclosing word.
///
/// Red-check: leave the field unwrapped by `wrap_double_tap_word_select`, and
/// the selection stays collapsed after the second tap, same as the first.
/// ```diff
/// src/text/editable_text/view_state.rs
/// -let field = self.wrap_double_tap_word_select(field, view, gestures, drag_anchor);
/// +let field = field.boxed();
/// ```
#[test]
pub(crate) fn a_double_tap_selects_the_word_under_it() {
    let controller = TextEditingController::with_text("hello world");
    let focus_node = FocusNode::with_debug_label("double-tapped field");
    let mut t = Tester::mount_in(
        named_field(EditableText::new(
            controller.clone(),
            Rc::clone(&focus_node),
        )),
        TestWindow::new(WindowSpec::new(200, 40)),
    );

    // First tap: places a collapsed caret, same as
    // `a_tap_places_the_caret_where_it_landed`.
    let mouse = HeldPointer::mouse();
    let at = field_point(&mut t, 1.0, 5.0);
    mouse.press(&mut t, at);
    mouse.release(&mut t);
    assert!(
        !controller.has_selection(),
        "the first tap alone only collapses"
    );

    // Advance the presentation-owned arena clock past the debounce interval,
    // while remaining inside the double-tap window.
    t.pump_for(Duration::from_millis(40));
    // Second tap, same spot: `on_double_tap_down` widens it to the word.
    mouse.press(&mut t, at);

    assert_eq!(
        controller.selection(),
        0..5,
        "a double-tap at the start of \"hello\" selects the whole word"
    );
    mouse.release(&mut t);
    t.finish();
}

/// A double tap in an obscured field selects all of it, as a long press does: the mask is one
/// word, whose parts would show where the words of a password begin.
#[test]
pub(crate) fn a_double_tap_in_an_obscured_field_selects_all_of_it() {
    let controller = TextEditingController::with_text("hello world");
    let mut t = Tester::mount_in(
        named_field(
            EditableText::new(
                controller.clone(),
                FocusNode::with_debug_label("double-tapped password"),
            )
            .obscure_text(true),
        ),
        TestWindow::new(WindowSpec::new(200, 40)),
    );
    let mouse = HeldPointer::mouse();
    let at = field_point(&mut t, 1.0, 5.0);
    mouse.press(&mut t, at);
    mouse.release(&mut t);
    t.pump_for(Duration::from_millis(40));
    mouse.press(&mut t, at);
    assert_eq!(controller.selection(), 0..11);
    mouse.release(&mut t);
    t.finish();
}

/// The line breaks an input method writes go in as a paste's do: none in a field of one line,
/// each a line feed in a field of many. The caret stays after what came before it, and the
/// owner hears the text the field holds. A break the application set is the field's own.
#[test]
pub(crate) fn an_input_method_brings_only_the_breaks_the_field_takes() {
    use flui_platform::ImeEvent;
    use flui_widgets::FieldLines;

    let commit = |text: &str| ImeEvent::Commit(text.to_owned());
    let preedit = |text: &str, caret: usize| ImeEvent::Preedit {
        text: text.to_owned(),
        cursor: Some((caret, caret)),
    };
    for (lines, set, event, text, caret) in [
        (FieldLines::ONE, "", commit("one\r\ntwo"), "onetwo", 6),
        (FieldLines::ONE, "", commit("\n"), "", 0),
        (FieldLines::ONE, "a\nb", commit("c\nd"), "a\nbcd", 5),
        (FieldLines::ONE, "", preedit("one\ntwo", 5), "onetwo", 4),
        (FieldLines::many(..), "", commit("a\r\nb\rc"), "a\nb\nc", 5),
        (FieldLines::many(..), "x\n", commit("\n"), "x\n\n", 3),
    ] {
        let controller = TextEditingController::with_text(set);
        let node = FocusNode::with_debug_label("field written by an input method");
        let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
        let hears = Rc::clone(&heard);
        let mut harness = crate::common::harness::mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&node))
                .lines(lines)
                .on_changed(move |_ctx, text| hears.borrow_mut().push(text.to_owned())),
        );
        let _ = node.request_focus();
        harness.tick();
        harness.dispatch_ime(&event);
        let case = format!("{event:?} into {set:?}");
        assert_eq!(controller.text(), text, "{case}");
        assert_eq!(controller.caret_byte_offset(), caret, "{case}");
        let committed = controller.committed_text();
        if committed == set {
            assert!(heard.borrow().is_empty(), "{case}: {:?}", heard.borrow());
        } else {
            assert_eq!(*heard.borrow(), [committed], "{case}");
        }
        harness.dispatch_ime(&commit("!"));
        assert!(controller.composing_range().is_none(), "{case}");
        assert_eq!(
            controller.caret_byte_offset(),
            controller.text_len(),
            "{case}"
        );
    }
}

/// How the clusters the painter lays `text` out in differ from [`graphemes`], with each U+FFFC of
/// it a box and with none.
fn differing_clusters(text: &str) -> Option<String> {
    use flui_foundation::TextDirection;
    use flui_painting::text_boundaries::graphemes;
    use flui_painting::typography::TextCharacter;
    use flui_painting::typography::{InlineSpan, PlaceholderAlignment, PlaceholderSpan, TextSpan};
    use flui_painting::{FontCollection, TextContext, TextPainter};

    let boxed = |text: &str| {
        let mut pieces = text.split('\u{FFFC}');
        let first = TextSpan::new(pieces.next().unwrap_or_default());
        pieces.fold(first, |text, piece| {
            let placeholder = PlaceholderSpan::fixed(8.0, 8.0, PlaceholderAlignment::Middle);
            text.with_child(placeholder)
                .with_child(TextSpan::new(piece))
        })
    };
    let expected: Vec<_> = graphemes(text).collect();
    let laid_out = |span: TextSpan| -> Vec<TextCharacter> {
        let mut painter = TextPainter::new()
            .with_text(span)
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut TextContext::new(&FontCollection::new()), 0.0, 1000.0)
            .expect("lays out");
        let lines = painter.line_layouts().iter();
        lines
            .flat_map(|line| line.runs.iter().flat_map(|run| run.characters.clone()))
            .collect()
    };
    let plain = |text: &str| TextSpan::new(text);
    type Form<'a> = (&'static str, &'a dyn Fn(&str) -> TextSpan);
    let forms: [Form<'_>; 2] = [("no box", &plain), ("a box", &boxed)];
    forms.into_iter().find_map(|(form, of)| {
        assert_eq!(InlineSpan::from(of(text)).to_plain_text(), text);
        let width = |character: &TextCharacter| character.right - character.left;
        let characters = laid_out(of(text));
        let painted: Vec<_> = characters.iter().map(|one| one.range.clone()).collect();
        // A cluster shared with what follows would give the character a part of its width.
        let alone = width(&laid_out(of("\u{FFFC}"))[0]);
        let shares = characters
            .iter()
            .any(|one| &text[one.range.clone()] == "\u{FFFC}" && (width(one) - alone).abs() > 0.01);
        (painted != expected || shares).then(|| {
            format!(
                "{text:?} with {form}: painted {characters:?}, {alone} alone, stepped {expected:?}"
            )
        })
    })
}

/// The arrow keys stop on the grapheme boundaries the painter clusters text
/// by and snaps a tap to (`flui_painting::text_boundaries`, ICU4X): right
/// arrow from the start stops at each cluster's end, left arrow from the
/// end at each cluster's start, and one Backspace removes one cluster. The
/// texts hold a ZWJ family, two regional-indicator flags, stacked combining
/// marks, a CR LF and the Devanagari conjunct "क्षि", one cluster since
/// UAX #29's conjunct rule (GB9c). The last text holds a U+FFFC with a combining mark behind it, laid
/// out once as a box and once as a character with no box: UAX #29 joins the two, and here they are
/// two clusters to the painter and to the editor (ADR-0452 §9). Fails if the editor clusters by another
/// segmenter that splits any of them differently: then a caret can stop
/// where a tap never lands, or a Backspace leaves part of what was drawn as
/// one character.
#[test]
pub(crate) fn the_editor_steps_the_graphemes_the_painter_snaps_to() {
    use flui_painting::text_boundaries::graphemes;

    let texts = [
        "a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F466}b",
        "\u{1F1FA}\u{1F1F8}\u{1F1EB}\u{1F1F7}",
        "e\u{301}\u{302}x",
        "a\r\nb",
        "\u{915}\u{94D}\u{937}\u{93F}",
        "a\u{FFFC}\u{301}b",
    ];
    let mut failures = Vec::new();
    for text in texts {
        let clusters: Vec<_> = graphemes(text).collect();
        failures.extend(differing_clusters(text));
        let controller = TextEditingController::with_text(text);

        controller.set_caret_byte_offset(0);
        let mut right = Vec::new();
        for _ in 0..text.len() {
            controller.move_caret_right();
            right.push(controller.caret_byte_offset());
            if controller.caret_byte_offset() == text.len() {
                break;
            }
        }
        let ends: Vec<usize> = clusters.iter().map(|cluster| cluster.end).collect();

        controller.set_caret_byte_offset(text.len());
        let mut left = Vec::new();
        for _ in 0..text.len() {
            controller.move_caret_left();
            left.push(controller.caret_byte_offset());
            if controller.caret_byte_offset() == 0 {
                break;
            }
        }
        let starts: Vec<usize> = clusters.iter().rev().map(|cluster| cluster.start).collect();

        let mut backspaces = 0;
        while !controller.text().is_empty() && backspaces <= text.len() {
            controller.move_caret_end();
            controller.backspace();
            backspaces += 1;
        }

        if right != ends || left != starts || backspaces != clusters.len() {
            failures.push(format!(
                "{text:?}: right {right:?} vs {ends:?}, left {left:?} vs {starts:?}, \
                 {backspaces} backspaces for {} clusters",
                clusters.len()
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

// ------------------------------------------------------------------
// The field as a text store (ADR-0090)
//
// The conformance kit (`text_store_kit.rs`) certifies the contract; these
// pin what is specific to `EditableText`: how the store's UTF-16 surface
// maps onto the controller, and when the field and the platform hear of
// each other's changes.
// ------------------------------------------------------------------

pub(crate) mod text_store {
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_interaction::focus::FocusNode;
    use flui_platform::text::store::{
        LockGrant, LockOutcome, LockTiming, Selection, TextStore, TextStoreEdit, TextStoreError,
        TextStoreRead, utf16::Utf16Offset,
    };
    use flui_widgets::{EditableText, TextEditingController};

    use super::character_key_event;
    use crate::common::harness::{Harness, mount_with_ime};

    /// "a", a supplementary emoji, "e" plus a combining acute, a ZWJ family
    /// and a flag: every offset kind the UTF-16 surface has to map.
    const CORPUS: &str = "a😀e\u{301}👨‍👩‍👧🇯🇵";

    fn at(units: usize) -> Utf16Offset {
        Utf16Offset::new(units)
    }

    fn focused(controller: &TextEditingController) -> (Harness, Rc<FocusNode>) {
        let focus_node = FocusNode::with_debug_label("text store field");
        let mut harness = mount_with_ime(EditableText::new(
            controller.clone(),
            Rc::clone(&focus_node),
        ));
        let _ = focus_node.request_focus();
        harness.tick();
        (harness, focus_node)
    }

    fn store(harness: &Harness) -> Rc<dyn TextStore> {
        harness
            .active_text_store()
            .expect("the focused field is the active IME client")
    }

    fn read<R: 'static>(
        store: &Rc<dyn TextStore>,
        body: impl FnOnce(&dyn TextStoreRead) -> R + 'static,
    ) -> R {
        store.read_now(body).expect("a free store reads at once")
    }

    fn edit<R: 'static>(
        store: &Rc<dyn TextStore>,
        body: impl FnOnce(&mut dyn TextStoreEdit) -> R + 'static,
    ) -> R {
        store.edit_now(body).expect("a free store edits at once")
    }

    #[test]
    pub(crate) fn rtl_scalar_rect_midpoints_resolve_to_the_source_scalar() {
        use flui_foundation::geometry::Point;
        use flui_platform::text::store::{PointMode, utf16::Utf16Range};
        let controller = TextEditingController::with_text("אב");
        let (harness, _focus) = focused(&controller);
        let field = store(&harness);
        read(&field, |session| {
            for scalar in 0..2 {
                let from = session
                    .rect_for_range(Utf16Range::collapsed(at(scalar)))
                    .expect("laid-out scalar caret")
                    .bounds;
                let to = session
                    .rect_for_range(Utf16Range::collapsed(at(scalar + 1)))
                    .expect("laid-out next scalar caret")
                    .bounds;
                assert!(from.origin.x > to.origin.x, "Hebrew source carets descend");
                let point = Point::new(
                    from.origin.x.midpoint(to.origin.x),
                    from.origin.y + from.size.height / 2.0,
                );
                assert_eq!(
                    session.index_at_point(point, PointMode::EXACT),
                    Ok(at(scalar))
                );
                assert_eq!(
                    session.index_at_point(from.origin, PointMode::NEAREST),
                    Ok(at(scalar))
                );
            }
        });
    }

    /// The store's UTF-16 offsets and the controller's UTF-8 bytes name the
    /// same positions, in both directions.
    #[test]
    pub(crate) fn store_offsets_match_controller_bytes_across_surrogates_and_graphemes() {
        let controller = TextEditingController::with_text(CORPUS);
        let (harness, _focus) = focused(&controller);
        let store = store(&harness);

        // Platform to controller: UTF-16 13 is the flag's start, byte 26.
        let set = edit(&store, |session| {
            session.set_selection(Selection {
                anchor: at(13),
                active: at(1),
            })
        });
        assert_eq!(set, Ok(()));
        assert_eq!(controller.selection(), 1..26);
        assert_eq!(
            controller.caret_byte_offset(),
            1,
            "the active end is the caret"
        );

        // Controller to platform: bytes 5..8 ("e" and its mark) are 3..5.
        controller.set_selection(5, 8);
        let seen = read(&store, |session| session.selection());
        assert_eq!(
            seen,
            Selection {
                anchor: at(3),
                active: at(5)
            }
        );
        assert_eq!(read(&store, |session| session.document_len()), at(17));
    }

    /// A commit the input method sent inside a frame is queued; when that
    /// frame fails before its commit anchor, the commit is still queued as
    /// the next key arrives, and the key lands after it.
    ///
    /// Red-check: drop `run_deferred_before_app_edit` from the key handler, and
    /// the key lands while the commit is still queued and the text reads "b".
    /// ```diff
    /// src/text/editable_text.rs
    /// -calls.run(|| store.run_deferred_before_app_edit());
    /// ```
    #[test]
    pub(crate) fn typing_after_a_deferred_commit_lands_after_the_commit() {
        let controller = TextEditingController::new();
        let (mut harness, _focus) = focused(&controller);
        let field = store(&harness);
        let text_in_frame = Rc::new(RefCell::new(None));
        let (observed_controller, observed_text) = (controller.clone(), Rc::clone(&text_in_frame));
        harness
            .post_frame_handle()
            .schedule(move |_| {
                let outcome = flui_platform::text::store::project_ime_event(
                    &*field,
                    &flui_platform::ImeEvent::Commit("A".to_owned()),
                    drop,
                );
                assert_eq!(outcome, Ok(LockOutcome::Deferred));
                *observed_text.borrow_mut() = Some(observed_controller.text());
                panic!("the frame fails after the commit was queued");
            })
            .expect("post-frame handle installed");
        // A post-frame callback asks for no frame; the frame it runs in is asked for.
        harness
            .post_frame_handle()
            .schedule_frame()
            .expect("post-frame handle installed");

        let failed = flui_foundation::panic::catch(|| harness.tick());
        assert!(failed.is_err(), "the failing frame is raised");
        assert_eq!(
            text_in_frame.borrow().as_deref(),
            Some(""),
            "inside the frame the commit waits for the anchor"
        );
        assert_eq!(
            controller.text(),
            "",
            "the failed frame never reached its anchor, so the commit is still queued"
        );

        let handled = harness
            .focus_manager()
            .dispatch_key_event(&character_key_event('b'))
            .is_handled();
        assert!(handled);
        assert_eq!(controller.text(), "Ab");
    }

    /// `on_changed` runs once the platform's session has released its lock:
    /// it receives the committed text (the composition left out), and a
    /// synchronous lock it requests is granted and sees the session's
    /// result.
    ///
    /// Red-check: call `on_changed` from the session's write-back, under the lock,
    /// and the nested request is refused.
    /// ```diff
    /// src/text/text_store.rs
    /// -.and_then(|after| self.edits.accept().map(|on_changed| (after, on_changed))),
    /// +.and_then(|after| {
    /// +    let mut calls = OwnerCalls::new();
    /// +    if let Some(on_changed) = self.edits.accept() {
    /// +        self.edits.deliver(on_changed, after.as_str(), &mut calls);
    /// +    }
    /// +    calls.resume();
    /// +    None
    /// +}),
    /// ```
    /// Red-check: compare the whole text, and the owner receives the preedit.
    /// ```diff
    /// src/text/text_store.rs
    /// -.then(|| doc.committed());
    /// +.then(|| doc.text.clone());
    /// @@
    /// -.filter(|after| *after != original.committed())
    /// +.filter(|after| *after != original.text)
    /// ```
    #[test]
    pub(crate) fn on_changed_runs_after_the_lock_is_released() {
        use flui_platform::text::store::{Composition, utf16::Utf16Range};
        type Seen = Result<(Utf16Offset, Option<Utf16Range>), TextStoreError>;
        let controller = TextEditingController::new();
        let focus_node = FocusNode::with_debug_label("settled field");
        let slot: Rc<RefCell<Option<Rc<dyn TextStore>>>> = Rc::new(RefCell::new(None));
        type Heard = Rc<RefCell<Vec<(String, Option<Seen>)>>>;
        let heard: Heard = Rc::new(RefCell::new(Vec::new()));
        let (store_slot, sink) = (Rc::clone(&slot), Rc::clone(&heard));
        let mut harness = mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&focus_node)).on_changed(
                move |_ctx, text| {
                    let store = store_slot.borrow().clone();
                    let seen = store.map(|store| {
                        store.read_now(|session| {
                            (
                                session.document_len(),
                                session.composition().map(|composition| composition.range),
                            )
                        })
                    });
                    sink.borrow_mut().push((text.to_owned(), seen));
                },
            ),
        );
        let _ = focus_node.request_focus();
        harness.tick();
        let field = store(&harness);
        *slot.borrow_mut() = Some(Rc::clone(&field));
        let composing = Utf16Range::try_new(at(2), at(6)).expect("ordered");
        edit(&field, move |session| {
            session.insert_at_selection("東京").expect("in range");
            session.insert_at_selection("おおさか").expect("in range");
            session
                .set_composition(Some(Composition {
                    range: composing,
                    hides_caret: false,
                }))
                .expect("in range");
        });
        // The store holds `on_changed`, which holds the slot.
        slot.borrow_mut().take();
        assert_eq!(
            *heard.borrow(),
            vec![("東京".to_owned(), Some(Ok((at(6), Some(composing)))),)],
            "one owner notification with the committed text, its lock granted after the session"
        );
        assert_eq!(controller.text(), "東京おおさか");
    }

    /// The owner reads the controller from `on_changed` and from a listener,
    /// after a key edit and after a platform session: neither runs while
    /// the controller is borrowed.
    ///
    /// Red-check: notify the listeners of a key edit while the controller's state
    /// is still borrowed, and the listener's read panics.
    /// ```diff
    /// src/text/controller.rs
    /// -recovery.run(|| self.notifier.notify_listeners());
    /// -}
    /// -recovery.finish();
    /// +recovery.run(|| {
    /// +    let _held = self.inner.borrow_mut();
    /// +    self.notifier.notify_listeners()
    /// +});
    /// +}
    /// +recovery.finish();
    /// ```
    /// Red-check: the same for a platform session's notification.
    /// ```diff
    /// src/text/controller.rs
    /// -pub(super) fn notify_changed(&self) {
    /// +pub(super) fn notify_changed(&self) {
    /// +    let _held = self.inner.borrow_mut();
    /// ```
    #[test]
    pub(crate) fn the_owner_reads_the_controller_from_its_callbacks() {
        use flui_foundation::Listenable as _;

        let controller = TextEditingController::new();
        let focus_node = FocusNode::with_debug_label("reading field");
        let changed = Rc::new(RefCell::new(Vec::new()));
        let (reader, sink) = (controller.clone(), Rc::clone(&changed));
        let mut harness = mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&focus_node)).on_changed(
                move |_ctx, text| {
                    sink.borrow_mut()
                        .push((text.to_owned(), reader.text(), reader.selection()));
                },
            ),
        );
        let heard = Rc::new(RefCell::new(Vec::new()));
        let (listened, log) = (controller.clone(), Rc::clone(&heard));
        let _listener = controller.listen(Rc::new(move || {
            log.borrow_mut().push(listened.text());
        }));
        let _ = focus_node.request_focus();
        harness.tick();

        let handled = harness
            .focus_manager()
            .dispatch_key_event(&character_key_event('a'))
            .is_handled();
        assert!(handled);
        edit(&store(&harness), |session| {
            session.insert_at_selection("b").expect("in range");
        });

        assert_eq!(
            *changed.borrow(),
            vec![
                ("a".to_owned(), "a".to_owned(), 1..1),
                ("ab".to_owned(), "ab".to_owned(), 2..2),
            ],
            "on_changed read the controller after each edit"
        );
        assert_eq!(*heard.borrow(), ["a", "ab"], "the listener read it too");
    }

    /// A field that gains focus is the store the window's input-method host
    /// serves; losing focus ends its composition, then takes it away
    /// (ADR-0135, ADR-0142 item 4). The pull window is the one Windows
    /// offers.
    ///
    /// Red-check: have the presentation's text-input owner skip its host, and
    /// the host hears nothing and serves no store.
    /// ```diff
    /// /crates/flui-interaction/src/text_input/mod.rs
    /// -let Some(host) = self.pull_host() else {
    /// -return;
    /// -};
    /// -let Some(op) = state.host_ops.pop_front() else {
    /// +let Some(host) = self.pull_host().filter(|_| false) else {
    /// +return;
    /// +};
    /// +let Some(op) = state.host_ops.pop_front() else {
    /// ```
    #[test]
    pub(crate) fn focus_gain_and_loss_reach_the_store_host() {
        use flui_testing::text_store_host::StoreHostCall;

        let controller = TextEditingController::with_text("ab");
        let (mut harness, focus_node) = focused(&controller);
        assert_eq!(harness.store_host_calls(), [StoreHostCall::Focus]);
        edit(&store(&harness), |session| {
            session.insert_at_selection("c").expect("insert");
        });
        assert_eq!(controller.text(), "abc", "the host serves this field");

        focus_node.unfocus();
        harness.tick();
        assert_eq!(
            harness.store_host_calls(),
            [
                StoreHostCall::Focus,
                StoreHostCall::CompleteComposition,
                StoreHostCall::Unfocus
            ]
        );
        assert!(harness.active_text_store().is_none());
    }

    /// A field that lost the input from inside a grant of the input method, which then failed, owes its commit; the
    /// window that closes before the next turn still has the field write it (ADR-0142 item 6).
    #[test]
    pub(crate) fn a_commit_left_waiting_is_written_as_the_window_closes() {
        let controller = TextEditingController::with_text("ab");
        let (harness, focus_node) = focused(&controller);
        harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
            text: "とう".to_owned(),
            cursor: None,
        });
        let leaves = LockGrant::read(move |_| {
            focus_node.unfocus();
            panic!("the grant");
        });
        let field = store(&harness);
        let failed = flui_foundation::panic::catch(|| {
            let _ = field.request_lock(leaves, LockTiming::Sync);
        });
        assert!(failed.is_err(), "the grant fails");
        assert!(controller.is_composing(), "the commit waits");
        drop(harness);
        assert!(!controller.is_composing(), "the window's close writes it");
        assert_eq!(controller.text(), "abとう");
    }

    /// Application code that runs inside a call of the platform ends the composition, which the host puts off until
    /// that call returns, and closes the window there: the word is written, and the application hears of it.
    #[test]
    pub(crate) fn a_word_put_off_as_the_window_closes_is_heard() {
        use flui_platform::text::store::{Composition, utf16::Utf16Range};
        type Open = (Harness, Rc<FocusNode>);

        let controller = TextEditingController::with_text("ab");
        let heard = Rc::new(RefCell::new(Vec::new()));
        let window: Rc<RefCell<Option<Open>>> = Rc::default();
        let (log, closing) = (Rc::clone(&heard), Rc::clone(&window));
        let (harness, focus_node) = focused_with(&controller, move |text| {
            log.borrow_mut().push(text.to_owned());
            let taken = closing.borrow_mut().take();
            if let Some((harness, focus_node)) = taken {
                focus_node.unfocus();
                drop(harness);
            }
        });
        harness.put_completions_off();
        let field = store(&harness);
        *window.borrow_mut() = Some((harness, focus_node));
        edit(&field, |session| {
            session.insert_at_selection("c").expect("in range");
            session.insert_at_selection("とう").expect("in range");
            session
                .set_composition(Some(Composition {
                    range: Utf16Range::try_new(at(3), at(5)).expect("ordered"),
                    hides_caret: false,
                }))
                .expect("in range");
        });
        assert!(
            window.borrow().is_none(),
            "the window closed inside the call"
        );
        assert!(!controller.is_composing(), "the composition ended");
        assert_eq!(*heard.borrow(), ["abc", "abcとう"]);
    }

    /// A field unmounted while an input method composes in it (a route
    /// changed by the program) keeps the preedit it shows as committed text,
    /// without `on_changed`; a conversion the input method queued in the
    /// frame that unmounts it is dropped, and every later lock is refused
    /// (ADR-0142 item 4).
    ///
    /// Red-check: have `dispose` only detach, and the controller is still
    /// composing.
    /// ```diff
    /// src/text/editable_text/view_state.rs
    /// -calls.run(|| controller.end_composition());
    /// ```
    #[test]
    pub(crate) fn a_conversion_queued_for_an_unmounted_field_is_dropped() {
        let controller = TextEditingController::with_text("ab");
        let changed = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&changed);
        let focus_node = FocusNode::with_debug_label("unmounted mid-composition");
        let mut harness = mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&focus_node))
                .on_changed(move |_ctx, text| sink.borrow_mut().push(text.to_owned())),
        );
        let _ = focus_node.request_focus();
        harness.tick();
        harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
            text: "とうきょう".to_owned(),
            cursor: Some(("とうきょう".len(), "とうきょう".len())),
        });
        assert!(controller.is_composing(), "precondition: composing");
        let field = store(&harness);

        // The input method converts at the start of the frame that removes
        // the field, ahead of its build.
        let outcome = Rc::new(RefCell::new(None));
        let (queued, target) = (Rc::clone(&outcome), Rc::clone(&field));
        let driver = harness
            .with_build_owner_mut(|owner| owner.async_driver().cloned())
            .expect("the runtime installs its async driver");
        let _task = driver.spawn_local(Box::pin(async move {
            *queued.borrow_mut() = Some(flui_platform::text::store::project_ime_event(
                &*target,
                &flui_platform::ImeEvent::Commit("東京".to_owned()),
                drop,
            ));
        }));
        harness.swap_root(flui_widgets::SizedBox::square(10.0));
        harness.tick();

        assert_eq!(
            *outcome.borrow(),
            Some(Ok(LockOutcome::Deferred)),
            "the conversion was queued in the frame that unmounted the field"
        );
        assert!(!controller.is_composing(), "the composition is committed");
        assert_eq!(
            controller.text(),
            "abとうきょう",
            "the preedit it showed is the committed text; the queued conversion is dropped"
        );
        assert!(
            changed.borrow().is_empty(),
            "no on_changed once dispose began: {:?}",
            changed.borrow()
        );
        assert_eq!(
            field.request_lock(LockGrant::read(|_| {}), LockTiming::Sync),
            Err(TextStoreError::Detached),
            "a later lock is refused"
        );
    }

    /// Unmounting a composing field commits its preedit into the controller
    /// once, on a pull and on a push window: unmounted while focused, the
    /// field commits in place; unmounted after a blur, the blur already
    /// committed and the unmount commits nothing more; a field mounted again
    /// on the same controller and unmounted unfocused commits nothing either.
    ///
    /// Red-check: have `dispose` only detach, and the focused rows are still
    /// composing.
    /// ```diff
    /// src/text/editable_text/view_state.rs
    /// -calls.run(|| controller.end_composition());
    /// ```
    #[test]
    pub(crate) fn unmounting_a_composing_field_commits_the_preedit_once() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use flui_foundation::Listenable as _;

        use crate::common::harness::mount_with_push_ime;

        fn field(
            controller: &TextEditingController,
            node: &Rc<FocusNode>,
            changed: &Rc<RefCell<Vec<String>>>,
        ) -> EditableText {
            let sink = Rc::clone(changed);
            EditableText::new(controller.clone(), Rc::clone(node))
                .on_changed(move |_ctx, text| sink.borrow_mut().push(text.to_owned()))
        }

        fn run(pull: bool, blur_first: bool) {
            let controller = TextEditingController::with_text("ab");
            let node = FocusNode::with_debug_label("composing field");
            let changed = Rc::new(RefCell::new(Vec::new()));
            let view = field(&controller, &node, &changed);
            let mut harness = if pull {
                mount_with_ime(view)
            } else {
                mount_with_push_ime(view)
            };
            let _ = node.request_focus();
            harness.tick();
            harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
                text: "東京".to_owned(),
                cursor: Some(("東京".len(), "東京".len())),
            });
            assert!(controller.is_composing(), "precondition: composing");
            let notified = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&notified);
            let listener = controller.listen(Rc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }));

            if blur_first {
                node.unfocus();
                harness.tick();
                assert!(!controller.is_composing(), "the blur committed");
            }
            harness.swap_root(flui_widgets::SizedBox::square(10.0));
            harness.tick();
            assert!(!controller.is_composing(), "the composition is committed");
            assert_eq!(controller.text(), "ab東京", "keeping its text, once");
            assert_eq!(
                notified.load(Ordering::SeqCst),
                1,
                "the controller's listeners hear the commit once"
            );
            let expected: &[&str] = if blur_first { &["ab東京"] } else { &[] };
            assert_eq!(
                *changed.borrow(),
                expected,
                "only a blur reports the commit to on_changed"
            );

            let again = FocusNode::with_debug_label("mounted again");
            harness.swap_root(field(&controller, &again, &changed));
            harness.tick();
            harness.swap_root(flui_widgets::SizedBox::square(10.0));
            harness.tick();
            drop(listener);
            assert_eq!(controller.text(), "ab東京", "a second unmount adds nothing");
            assert_eq!(
                notified.load(Ordering::SeqCst),
                1,
                "a second unmount commits nothing"
            );
            assert_eq!(*changed.borrow(), expected);
        }

        crate::common::cases::run_cases(
            "unmounting a composing field",
            &[
                ("pull, unmounted focused", (|| run(true, false)) as fn()),
                ("pull, unmounted after a blur", || run(true, true)),
                ("push, unmounted focused", || run(false, false)),
                ("push, unmounted after a blur", || run(false, true)),
            ],
        );
    }

    thread_local! {
        /// The field a controller listener reaches: a listener is
        /// `Send + Sync` and the store is not.
        static LISTENED_FIELD: RefCell<Option<Rc<dyn TextStore>>> = const { RefCell::new(None) };
    }

    /// A controller listener that answers the session it hears of with a
    /// synchronous session of its own: each committed session is one
    /// `on_changed`, in commit order, with the committed text that session
    /// produced; the nested one settles inside the outer's and absorbs
    /// nothing of it.
    ///
    /// It fails if `settle` runs the controller's listeners before the owed
    /// `on_changed`, or delivers the live committed text after them: the owner
    /// then hears the nested session's text out of order or twice.
    pub(crate) fn a_listener_session_inside_settle_is_its_own_on_changed() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        use flui_foundation::Listenable as _;

        let controller = TextEditingController::new();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&calls);
        let focus_node = FocusNode::with_debug_label("listener session field");
        let mut harness = mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&focus_node))
                .on_changed(move |_ctx, text| sink.borrow_mut().push(text.to_owned())),
        );
        let _ = focus_node.request_focus();
        harness.tick();
        let field = store(&harness);
        LISTENED_FIELD.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&field)));
        let answered = Arc::new(AtomicBool::new(false));
        let once = Arc::clone(&answered);
        let listener = controller.listen(std::rc::Rc::new(move || {
            if once.swap(true, Ordering::SeqCst) {
                return;
            }
            let field = LISTENED_FIELD.with(|slot| slot.borrow().clone());
            if let Some(field) = field {
                field
                    .edit_now(|session| session.insert_at_selection("b"))
                    .expect("the listener's session runs at once")
                    .expect("in range");
            }
        }));
        edit(&field, |session| {
            session.insert_at_selection("a").expect("in range");
        });
        drop(listener);
        LISTENED_FIELD.with(|slot| slot.borrow_mut().take());
        assert!(
            answered.load(Ordering::SeqCst),
            "the listener heard the session"
        );
        assert_eq!(controller.text(), "ab");
        assert_eq!(
            *calls.borrow(),
            ["a", "ab"],
            "one on_changed per committed session, in commit order, each with the text it committed"
        );
    }

    /// The application edits the field while the platform holds a lock (a
    /// nested modal loop, an async task): the platform's session is dropped,
    /// the application's edit stays, and the platform hears of it once the
    /// lock is released.
    ///
    /// Red-check: write the session back without comparing the controller's
    /// generation, and the text reads "ime" and the observer hears nothing.
    /// ```diff
    /// src/text/controller.rs
    /// -if !inner.generation.admits(generation) {
    /// -return None;
    /// -}
    /// +let _ = generation;
    /// ```
    #[test]
    pub(crate) fn an_app_edit_during_a_lock_is_not_overwritten() {
        use flui_platform::text::store::{TextChange, TextStoreObserver};
        struct Changes(Rc<RefCell<Vec<TextChange>>>);
        impl TextStoreObserver for Changes {
            fn text_changed(&self, change: TextChange) {
                self.0.borrow_mut().push(change);
            }
            fn selection_changed(&self) {}
            fn layout_changed(&self) {}
            fn status_changed(&self) {}
        }
        let controller = TextEditingController::new();
        let (harness, _focus) = focused(&controller);
        let field = store(&harness);
        let heard = Rc::new(RefCell::new(Vec::new()));
        field.set_observer(Some(Rc::new(Changes(Rc::clone(&heard)))));
        let app = controller.clone();
        edit(&field, move |session| {
            session.insert_at_selection("ime").expect("in range");
            app.set_text("app");
        });
        field.set_observer(None);
        assert_eq!(controller.text(), "app", "the application's edit stays");
        assert_eq!(
            *heard.borrow(),
            [TextChange {
                start: at(0),
                old_end: at(0),
                new_end: at(3),
            }],
            "the platform hears of the application's edit after the lock"
        );
    }

    /// A read the store answers `NoLayout` (the application changed the text
    /// and the frame has not laid it out) owes the input method a layout
    /// notification once the layout exists, even when the caret rect ends up
    /// where it was: the cursor-area loop only sends a rect that moved.
    ///
    /// Red-check: drop `settle_owed_layout` from `CursorAreaLoop::fire`, and the
    /// observer hears nothing after the frame.
    /// ```diff
    /// src/text/editable_text/cursor_area.rs
    /// -calls.run(|| store.settle_owed_layout());
    /// ```
    #[test]
    pub(crate) fn a_no_layout_answer_is_followed_by_a_layout_notification() {
        use flui_platform::text::store::{TextStoreError, TextStoreObserver, utf16::Utf16Range};
        struct Layouts(Rc<std::cell::Cell<usize>>);
        impl TextStoreObserver for Layouts {
            fn text_changed(&self, _: flui_platform::text::store::TextChange) {}
            fn selection_changed(&self) {}
            fn layout_changed(&self) {
                self.0.set(self.0.get() + 1);
            }
            fn status_changed(&self) {}
        }
        let controller = TextEditingController::with_text("ab");
        let (mut harness, _focus) = focused(&controller);
        controller.set_selection(0, 0);
        harness.tick();
        let field = store(&harness);
        let heard = Rc::new(std::cell::Cell::new(0));
        field.set_observer(Some(Rc::new(Layouts(Rc::clone(&heard)))));
        // The caret is back at the start of different text: its rect is the one
        // already sent.
        controller.set_text("ba");
        controller.set_selection(0, 0);
        let refused = read(&field, |session| {
            session.rect_for_range(Utf16Range::try_new(at(0), at(1)).expect("ordered"))
        });
        assert_eq!(
            refused.err(),
            Some(TextStoreError::NoLayout),
            "not laid out yet"
        );
        let before = heard.get();
        harness.tick();
        harness.tick();
        field.set_observer(None);
        assert!(
            heard.get() > before,
            "the observer was told that layout exists"
        );
    }

    /// The application gives the field another controller while an input
    /// method holds a read-write lock (a rebuild in a nested owner-thread
    /// loop): the session was made against the replaced controller, so it is
    /// dropped, and neither controller receives it.
    ///
    /// Red-check: drop the `is_same_controller` check in the store's write-back,
    /// and the replaced controller, whose generation did not move, receives "ime".
    /// ```diff
    /// src/text/text_store.rs
    /// -if !self.alive.get() || !self.controller.borrow().is_same_controller(controller) {
    /// +if !self.alive.get() {
    /// ```
    #[test]
    pub(crate) fn swapping_the_controller_during_a_grant_drops_the_session() {
        let old = TextEditingController::with_text("old");
        let new = TextEditingController::with_text("new");
        let focus_node = FocusNode::with_debug_label("swapped field");
        let harness = Rc::new(RefCell::new(mount_with_ime(EditableText::new(
            old.clone(),
            Rc::clone(&focus_node),
        ))));
        let _ = focus_node.request_focus();
        harness.borrow_mut().tick();
        let field = store(&harness.borrow());
        let (nested, replacement, node) =
            (Rc::clone(&harness), new.clone(), Rc::clone(&focus_node));
        edit(&field, move |session| {
            session.insert_at_selection("ime").expect("in range");
            nested
                .borrow_mut()
                .swap_root(EditableText::new(replacement, node));
        });
        assert_eq!(old.text(), "old", "the replaced controller is not written");
        assert_eq!(
            new.text(),
            "new",
            "the new controller keeps the application's text"
        );
    }

    /// A focused field whose `on_changed` runs `on_changed`.
    fn focused_with(
        controller: &TextEditingController,
        on_changed: impl Fn(&str) + 'static,
    ) -> (Harness, Rc<FocusNode>) {
        let focus_node = FocusNode::with_debug_label("owner failure field");
        let mut harness = mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&focus_node))
                .on_changed(move |_ctx, text| on_changed(text)),
        );
        let _ = focus_node.request_focus();
        harness.tick();
        (harness, focus_node)
    }

    /// The text of the panic `run` raised, if it raised one.
    fn raised(run: impl FnOnce()) -> Option<String> {
        let payload = flui_foundation::panic::catch(run).err()?;
        let text = payload.text().unwrap_or("an opaque payload").to_owned();
        drop(payload);
        Some(text)
    }

    /// An `on_changed` that records each committed text it receives and
    /// panics, naming the text, for the texts in `failing`.
    fn failing_owner(
        failing: &'static [&'static str],
    ) -> (Rc<RefCell<Vec<String>>>, impl Fn(&str) + 'static) {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&calls);
        (calls, move |text: &str| {
            sink.borrow_mut().push(text.to_owned());
            assert!(!failing.contains(&text), "owner failure on {text}");
        })
    }

    /// Queue `grants` read-write grants from a post-frame callback, inside
    /// the frame's transaction, so the next commit anchor runs them in order.
    fn queue_in_a_frame(harness: &mut Harness, field: &Rc<dyn TextStore>, grants: Vec<LockGrant>) {
        let field = Rc::clone(field);
        harness
            .post_frame_handle()
            .schedule(move |_| {
                for grant in grants {
                    assert_eq!(
                        field.request_lock(grant, LockTiming::Async),
                        Ok(LockOutcome::Deferred)
                    );
                }
            })
            .expect("post-frame handle installed");
        // A post-frame callback asks for no frame; the frame it runs in is asked for.
        harness
            .post_frame_handle()
            .schedule_frame()
            .expect("post-frame handle installed");
    }

    fn insert(text: &'static str) -> LockGrant {
        LockGrant::read_write(move |session| {
            session.insert_at_selection(text).expect("in range");
        })
    }

    /// A failure-path matrix for an `on_changed` that panics after an input
    /// method's grant (ADR-0142 item 2): the grant stands, the
    /// failure reaches the UI runtime's report exactly once, the first of two
    /// stays authoritative, the field keeps working, and the platform hears
    /// of an owner's edit before the next grant runs.
    #[test]
    pub(crate) fn a_panicking_on_changed_is_reported_once_and_the_field_keeps_working() {
        crate::common::cases::run_cases(
            "panicking on_changed",
            &[
                (
                    "a failure after a direct grant reaches the next owner turn once",
                    a_failure_after_a_direct_grant_reaches_the_next_owner_turn_once as fn(),
                ),
                (
                    "a failure in a dispatched commit is raised by the dispatch",
                    a_failure_in_a_dispatched_commit_is_raised_by_the_dispatch,
                ),
                (
                    "of two failures at one anchor the first is reported",
                    of_two_failures_at_one_anchor_the_first_is_reported,
                ),
                (
                    "the platform hears of an owner edit before the next grant",
                    the_platform_hears_of_an_owner_edit_before_the_next_grant,
                ),
            ],
        );
    }

    fn a_failure_after_a_direct_grant_reaches_the_next_owner_turn_once() {
        let controller = TextEditingController::new();
        let (calls, owner) = failing_owner(&["a"]);
        let (mut harness, _focus) = focused_with(&controller, owner);
        let field = store(&harness);
        assert_eq!(
            field.request_lock(insert("a"), LockTiming::Sync),
            Ok(LockOutcome::Granted),
            "the owner's failure does not undo the grant"
        );
        assert_eq!(controller.text(), "a");
        assert_eq!(
            raised(|| harness.tick()),
            Some("owner failure on a".to_owned()),
            "the next owner turn reports the failure"
        );
        assert_eq!(raised(|| harness.tick()), None, "and reports it once");
        edit(&field, |session| {
            session.insert_at_selection("b").expect("in range");
        });
        assert_eq!(controller.text(), "ab", "the next grant runs");
        assert_eq!(*calls.borrow(), ["a", "ab"], "and its owner hears of it");
    }

    fn a_failure_in_a_dispatched_commit_is_raised_by_the_dispatch() {
        let controller = TextEditingController::new();
        let (calls, owner) = failing_owner(&["a"]);
        let (mut harness, _focus) = focused_with(&controller, owner);
        assert_eq!(
            raised(|| harness.dispatch_ime(&flui_platform::ImeEvent::Commit("a".to_owned()))),
            Some("owner failure on a".to_owned()),
            "the dispatch that ran the grant reports the failure"
        );
        assert_eq!(controller.text(), "a");
        assert_eq!(raised(|| harness.tick()), None, "it is reported once");
        harness.dispatch_ime(&flui_platform::ImeEvent::Commit("b".to_owned()));
        assert_eq!(controller.text(), "ab");
        assert_eq!(*calls.borrow(), ["a", "ab"]);
    }

    fn of_two_failures_at_one_anchor_the_first_is_reported() {
        let controller = TextEditingController::new();
        let (calls, owner) = failing_owner(&["a", "ab"]);
        let (mut harness, _focus) = focused_with(&controller, owner);
        let field = store(&harness);
        queue_in_a_frame(&mut harness, &field, vec![insert("a"), insert("b")]);
        assert_eq!(
            raised(|| harness.tick()),
            Some("owner failure on a".to_owned()),
            "the first failure stays authoritative"
        );
        assert_eq!(
            controller.text(),
            "ab",
            "the queue drained past the failure"
        );
        assert_eq!(*calls.borrow(), ["a", "ab"]);
        assert_eq!(
            raised(|| harness.tick()),
            None,
            "the second failure is retained, not reported"
        );
        edit(&field, |session| {
            session.insert_at_selection("c").expect("in range");
        });
        assert_eq!(
            *calls.borrow(),
            ["a", "ab", "abc"],
            "the next grant reaches its owner"
        );
    }

    fn the_platform_hears_of_an_owner_edit_before_the_next_grant() {
        use flui_platform::text::store::{TextChange, TextStoreObserver};
        struct Logged(Rc<RefCell<Vec<&'static str>>>);
        impl TextStoreObserver for Logged {
            fn text_changed(&self, _: TextChange) {
                self.0.borrow_mut().push("platform heard the owner's edit");
            }
            fn selection_changed(&self) {}
            fn layout_changed(&self) {}
            fn status_changed(&self) {}
        }
        let controller = TextEditingController::new();
        let app = controller.clone();
        let (mut harness, _focus) = focused_with(&controller, move |text| {
            if text == "a" {
                app.set_text("app");
                panic!("owner failure on {text}");
            }
        });
        let field = store(&harness);
        let log = Rc::new(RefCell::new(Vec::new()));
        field.set_observer(Some(Rc::new(Logged(Rc::clone(&log)))));
        let second = Rc::clone(&log);
        queue_in_a_frame(
            &mut harness,
            &field,
            vec![
                insert("a"),
                LockGrant::read_write(move |_| second.borrow_mut().push("second grant")),
            ],
        );
        assert_eq!(
            raised(|| harness.tick()),
            Some("owner failure on a".to_owned())
        );
        field.set_observer(None);
        assert_eq!(
            *log.borrow(),
            ["platform heard the owner's edit", "second grant"],
            "the owner's edit is reported before the next grant, though the owner panicked"
        );
        assert_eq!(controller.text(), "app");
    }

    /// Text entered through the focus manager remains editable in a narrow
    /// viewport: geometry, candidate placement and pointer insertion agree.
    #[test]
    pub(crate) fn long_input_reveals_the_caret_and_maps_visible_pointer_positions() {
        crate::common::cases::run_cases(
            "long input viewport",
            &[
                ("latin input", long_latin_input as fn()),
                ("rtl input", long_rtl_input),
                ("obscured input", long_obscured_input),
                (
                    "push candidate area",
                    long_input_reports_the_visible_candidate_area,
                ),
            ],
        );
    }

    /// A push-model platform places its candidate window from the area the
    /// field reports, which follows the visible caret, not its position in
    /// the whole text.
    fn long_input_reports_the_visible_candidate_area() {
        use flui_platform::{
            EventTime,
            input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey},
        };
        use flui_widgets::SizedBox;

        let controller = TextEditingController::new();
        let focus = FocusNode::new();
        let mut harness = crate::common::harness::mount_with_push_ime(
            SizedBox::new(60.0, 30.0).child(EditableText::new(controller, Rc::clone(&focus))),
        );
        let _ = focus.request_focus();
        let assert_visible = |harness: &Harness| {
            let candidate = harness
                .cursor_area_calls()
                .last()
                .copied()
                .expect("candidate area reported");
            assert!(
                candidate.origin.x >= -0.001 && candidate.origin.x + candidate.size.width <= 60.001,
                "IME candidate tracks the visible caret: {candidate:?}"
            );
        };
        for ch in "abcdefghijklmnopqrstuvwxyz".chars() {
            assert!(
                harness
                    .focus_manager()
                    .dispatch_key_event(&super::character_key_event(ch))
                    .is_handled()
            );
            harness.tick();
        }
        assert_visible(&harness);
        for key in [NamedKey::Home, NamedKey::End] {
            let event = KeyEvent::new(
                KeyState::Down(KeyPress::First),
                Key::Named(key),
                Code::Home,
                EventTime::from_nanos(0),
            );
            assert!(
                harness
                    .focus_manager()
                    .dispatch_key_event(&event)
                    .is_handled()
            );
            harness.tick();
            assert_visible(&harness);
        }
    }

    fn long_latin_input() {
        long_input("abcdefghijklmnopqrstuvwxyz", false);
    }

    fn long_rtl_input() {
        long_input("אבגדהוזחטיכלמנסעפצקרשת", false);
    }

    fn long_obscured_input() {
        long_input("abcdefghijklmnopqrstuvwxyz", true);
    }

    fn long_input(text: &'static str, obscured: bool) {
        use flui_foundation::geometry::Point;
        use flui_platform::text::store::{PointMode, TextStoreError, utf16::Utf16Range};
        use flui_platform::{
            EventTime,
            input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey},
        };
        use flui_widgets::SizedBox;

        let controller = TextEditingController::new();
        let focus = FocusNode::new();
        let mut harness = crate::common::harness::mount_with_ime(SizedBox::new(60.0, 30.0).child(
            EditableText::new(controller.clone(), Rc::clone(&focus)).obscure_text(obscured),
        ));
        let _ = focus.request_focus();
        for ch in text.chars() {
            assert!(
                harness
                    .focus_manager()
                    .dispatch_key_event(&super::character_key_event(ch))
                    .is_handled()
            );
            harness.tick();
        }
        assert_eq!(controller.text(), text);
        let field = store(&harness);
        let assert_visible = |_: &Harness| {
            let caret = controller.caret_byte_offset();
            let units = flui_platform::text::store::utf16::utf16_offset(&controller.text(), caret)
                .expect("controller caret is a scalar boundary");
            let rect = read(&field, move |session| {
                session
                    .rect_for_range(Utf16Range::collapsed(units))
                    .expect("laid-out caret")
                    .bounds
            });
            assert!(
                rect.origin.x >= -0.001 && rect.origin.x + rect.size.width <= 60.001,
                "active caret must stay inside the field for {text:?}: {rect:?}"
            );
            read(&field, move |session| {
                let mut hidden = 0;
                for scalar in 0..session.document_len().get() {
                    let from = session
                        .rect_for_range(Utf16Range::collapsed(at(scalar)))
                        .expect("scalar geometry")
                        .bounds;
                    let to = session
                        .rect_for_range(Utf16Range::collapsed(at(scalar + 1)))
                        .expect("next scalar geometry")
                        .bounds;
                    let x = from.origin.x.midpoint(to.origin.x);
                    if !(0.0..60.0).contains(&x) {
                        hidden += 1;
                        let point = Point::new(x, from.origin.y + from.size.height / 2.0);
                        assert_eq!(
                            session.index_at_point(point, PointMode::EXACT),
                            Err(TextStoreError::PointOutside),
                            "an offscreen glyph must not answer an exact viewport query"
                        );
                    }
                }
                assert!(hidden > 0, "long input has offscreen glyphs");
            });
            rect
        };
        assert_visible(&harness);
        let units = flui_platform::text::store::utf16::utf16_len(text);
        let full = read(&field, move |session| {
            session
                .rect_for_range(Utf16Range::try_new(at(0), units).expect("ordered document range"))
                .expect("laid-out document")
        });
        assert!(full.clipped, "long document exceeds the visible field");
        for key in [NamedKey::Home, NamedKey::End, NamedKey::Home, NamedKey::End] {
            let event = KeyEvent::new(
                KeyState::Down(KeyPress::First),
                Key::Named(key),
                Code::Home,
                EventTime::from_nanos(0),
            );
            assert!(
                harness
                    .focus_manager()
                    .dispatch_key_event(&event)
                    .is_handled()
            );
            harness.tick();
            assert_visible(&harness);
        }

        let select = KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::Named(NamedKey::ArrowLeft),
            Code::ArrowLeft,
            EventTime::from_nanos(0),
        )
        .with_modifiers(Modifiers::SHIFT);
        assert!(
            harness
                .focus_manager()
                .dispatch_key_event(&select)
                .is_handled()
        );
        harness.tick();
        let selected = read(&field, |session| {
            session
                .rect_for_range(session.selection().range())
                .expect("selected geometry")
        });
        assert!(
            !selected.clipped,
            "the selected adjacent grapheme uses viewport coordinates"
        );
        let end = KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::Named(NamedKey::End),
            Code::End,
            EventTime::from_nanos(0),
        );
        assert!(
            harness
                .focus_manager()
                .dispatch_key_event(&end)
                .is_handled()
        );
        harness.tick();

        // A visible suffix boundary is not the same x as its full-content
        // position. Tapping the caret must retain the byte insertion point.
        let rect = assert_visible(&harness);
        let before = controller.caret_byte_offset();
        harness.dispatch_pointer_down(rect.origin.x, rect.origin.y + rect.size.height / 2.0);
        harness.dispatch_pointer_up(rect.origin.x, rect.origin.y + rect.size.height / 2.0);
        assert_eq!(
            controller.caret_byte_offset(),
            before,
            "pointer inverse must include horizontal reveal"
        );
        assert!(
            harness
                .focus_manager()
                .dispatch_key_event(&super::character_key_event('!'))
                .is_handled()
        );
        assert_eq!(
            controller.text(),
            format!("{text}!"),
            "typing follows the tapped visible boundary"
        );
        harness.tick();
        assert_visible(&harness);

        harness.swap_root(SizedBox::new(30.0, 30.0).child(
            EditableText::new(controller.clone(), Rc::clone(&focus)).obscure_text(obscured),
        ));
        let units = flui_platform::text::store::utf16::utf16_len(&controller.text());
        let rect = read(&field, move |session| {
            session
                .rect_for_range(Utf16Range::collapsed(units))
                .expect("resized caret")
                .bounds
        });
        assert!(
            rect.origin.x >= -0.001 && rect.origin.x + rect.size.width <= 30.001,
            "resize reveals the same active caret: {rect:?}"
        );
        harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
            text: "xy".to_owned(),
            cursor: Some((0, 2)),
        });
        harness.tick();
        let composition = read(&field, |session| {
            session
                .rect_for_range(
                    session
                        .composition()
                        .expect("preedit established composition")
                        .range,
                )
                .expect("composition geometry")
        });
        assert!(
            !composition.clipped,
            "short preedit is revealed in the resized viewport"
        );
        assert!(
            composition.bounds.origin.x >= -0.001
                && composition.bounds.origin.x + composition.bounds.size.width <= 30.001,
            "composition geometry shares the text displacement: {composition:?}"
        );
    }

    #[test]
    pub(crate) fn editable_paint_places_long_text_under_the_viewport_clip() {
        use flui_layer::Layer;
        use flui_painting::DrawOp;
        use flui_painting::paint::Clip;
        use flui_widgets::SizedBox;
        let controller = TextEditingController::new();
        let focus = FocusNode::new();
        let mut laid = crate::common::lay_out(
            SizedBox::new(60.0, 30.0).child(EditableText::new(controller, Rc::clone(&focus))),
            crate::common::tight(60.0, 30.0),
        );
        let _ = focus.request_focus();
        for ch in "abcdefghijklmnopqrstuvwxyz".chars() {
            let _ = laid
                .focus_manager()
                .dispatch_key_event(&super::character_key_event(ch))
                .is_handled();
        }
        laid.tick();
        let tree = laid.layer_tree().expect("typing painted a frame");
        let mut text_pictures = 0;
        for (id, node) in tree.iter() {
            let Layer::Picture(picture) = node.layer() else {
                continue;
            };
            if !picture
                .picture()
                .iter()
                .any(|command| matches!(command.op, DrawOp::Paragraph { .. }))
            {
                continue;
            }
            text_pictures += 1;
            let mut parent = tree.parent(id);
            let mut clipped = false;
            while let Some(id) = parent {
                if let Some(Layer::ClipRect(clip)) = tree.layer(id) {
                    clipped |=
                        clip.clip_behavior() == Clip::HardEdge && clip.clip_rect().width() == 60.0;
                }
                parent = tree.parent(id);
            }
            assert!(
                clipped,
                "the text's actual picture must descend from its viewport clip"
            );
        }
        assert!(text_pictures > 0, "input produced painted text");
    }
}

/// Event context (ADR-0086): `on_changed` and `on_submitted` run inside a
/// write the field opens from the writer source it acquired in
/// `init_state`, whichever path made the edit.
pub(crate) mod event_context {
    use std::rc::Rc;

    use flui_interaction::focus::FocusNode;
    use flui_view::prelude::*;
    use flui_widgets::{EditableText, TextEditingController};

    use super::character_key_event;
    use crate::common::harness::{Harness, mount_with_ime};
    use crate::common::{ProbeSignals, SignalProbe};

    /// A focused field built by `field`, below a probe.
    fn mounted(
        field: impl Fn(ProbeSignals, TextEditingController, Rc<FocusNode>) -> EditableText + 'static,
    ) -> (SignalProbe, Harness, TextEditingController) {
        let controller = TextEditingController::new();
        let focus_node = FocusNode::with_debug_label("event field");
        let (probe_controller, probe_node) = (controller.clone(), Rc::clone(&focus_node));
        let probe = SignalProbe::new(move |signals| {
            field(signals, probe_controller.clone(), Rc::clone(&probe_node))
        });
        let mut harness = mount_with_ime(probe.view());
        let _ = harness.enter_owner_scope(|| focus_node.request_focus());
        harness.tick();
        (probe, harness, controller)
    }

    #[test]
    pub(crate) fn typing_writes_through_on_changed_and_rebuilds_its_reader() {
        let (probe, mut harness, _controller) = mounted(|signals, controller, node| {
            let count = signals.count;
            EditableText::new(controller, node)
                .on_changed(move |ctx, text| count.set(ctx, text.len() as u32))
        });

        let keys = harness.focus_manager();
        let _ = keys
            .dispatch_key_event(&character_key_event('a'))
            .is_handled();
        let _ = keys
            .dispatch_key_event(&character_key_event('b'))
            .is_handled();

        assert_eq!(probe.value(), Ok(2));
        harness.tick();
        assert_eq!(probe.reads().last(), Some(&2), "the reader rebuilt");
    }

    #[test]
    pub(crate) fn a_refused_write_in_on_changed_is_reported_not_panicked() {
        let (probe, harness, controller) = mounted(|signals, controller, node| {
            let released = signals.released;
            EditableText::new(controller, node).on_changed(move |ctx, _text| released.set(ctx, 1))
        });

        let (_, log) = flui_testing::log_capture::capture(|| {
            harness
                .focus_manager()
                .dispatch_key_event(&character_key_event('a'))
                .is_handled()
        });

        assert!(
            log.contains("an event callback's signal write was refused"),
            "the refusal is logged at the dispatch boundary: {log}"
        );
        assert_eq!(controller.text(), "a", "the edit itself landed");
        assert_eq!(probe.value(), Ok(0));
    }
}

/// Inserting before an existing mark joins a cluster; Backspace removes it whole.
#[test]
pub(crate) fn insertion_keeps_the_caret_after_the_joined_combining_cluster() {
    let controller = TextEditingController::with_text("\u{301}");
    controller.set_caret_byte_offset(0);
    controller.insert_str("e");
    assert_eq!(controller.text(), "e\u{301}");
    assert_eq!(controller.caret_byte_offset(), controller.text().len());
    controller.backspace();
    assert_eq!(controller.text(), "");
    controller.insert_str("ok");
    assert_eq!(controller.caret_byte_offset(), 2);
}

#[test]
pub(crate) fn deleting_a_separator_keeps_the_caret_after_the_joined_flag() {
    let controller = TextEditingController::with_text("🇦 🇧");
    controller.set_selection(4, 5);
    controller.insert_str("");
    assert_eq!(controller.text(), "🇦🇧");
    assert_eq!(controller.caret_byte_offset(), 8);
    controller.backspace();
    assert_eq!(controller.text(), "");
    controller.insert_str("x");
    assert_eq!(controller.caret_byte_offset(), 1);
}

fn selection_field() -> (Tester, TextEditingController, Rc<FocusNode>) {
    let controller = TextEditingController::with_text("hello world");
    let focus = FocusNode::with_debug_label("persistent selection contact");
    let t = Tester::mount_in(
        named_field(EditableText::new(controller.clone(), Rc::clone(&focus))),
        TestWindow::new(WindowSpec::new(500, 40)),
    );
    (t, controller, focus)
}

/// The point `x`, `y` of the window the selection field fills.
fn at(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

/// The touch contact named `id`: one pointer of the window's input.
fn selection_contact(id: &str) -> HeldPointer {
    HeldPointer::named(id, PointerDevice::Touch)
}

#[test]
pub(crate) fn selection_drag_survives_a_same_controller_rebuild() {
    let (mut t, controller, focus) = selection_field();
    let contact = selection_contact("contact-41");
    contact.press(&mut t, at(1.0, 5.0));
    let anchor = controller.caret_byte_offset();
    assert_eq!(anchor, 0);
    t.replace_root(named_field(
        EditableText::new(controller.clone(), Rc::clone(&focus)).caret_height(19.0),
    ));
    contact.move_to(&mut t, at(400.0, 5.0));
    assert_eq!(controller.selection().start, anchor);
    assert!(controller.selection().end > anchor);
    contact.cancel(&mut t);
    let next = selection_contact("contact-42");
    next.press(&mut t, at(400.0, 5.0));
    let next_anchor = controller.caret_byte_offset();
    next.move_to(&mut t, at(1.0, 5.0));
    assert!(controller.caret_byte_offset() < next_anchor);
    next.release(&mut t);
    t.finish();
}

fn foreign_selection_terminal(cancel: bool) {
    let (mut t, controller, _focus) = selection_field();
    let own = selection_contact("contact-51");
    let foreign = selection_contact("contact-52");
    own.press(&mut t, at(1.0, 5.0));
    let anchor = controller.caret_byte_offset();
    foreign.press(&mut t, at(150.0, 5.0));
    assert_eq!(
        controller.caret_byte_offset(),
        anchor,
        "first contact owns selection"
    );
    foreign.move_to(&mut t, at(400.0, 5.0));
    assert_eq!(
        controller.caret_byte_offset(),
        anchor,
        "foreign move cannot select"
    );
    if cancel {
        foreign.cancel(&mut t);
    } else {
        foreign.release(&mut t);
    }
    own.move_to(&mut t, at(400.0, 5.0));
    assert_eq!(controller.selection().start, anchor);
    assert!(
        controller.selection().end > anchor,
        "foreign terminal preserves own drag"
    );
    own.cancel(&mut t);
    let next = selection_contact("contact-53");
    next.press(&mut t, at(400.0, 5.0));
    let next_anchor = controller.caret_byte_offset();
    next.move_to(&mut t, at(1.0, 5.0));
    assert!(controller.caret_byte_offset() < next_anchor);
    next.release(&mut t);
    t.finish();
}

#[test]
pub(crate) fn foreign_release_preserves_the_selection_contact() {
    foreign_selection_terminal(false);
}
#[test]
pub(crate) fn foreign_cancel_preserves_the_selection_contact() {
    foreign_selection_terminal(true);
}

fn selection_retarget(replace: bool) {
    let (mut t, old, focus) = selection_field();
    let own = selection_contact("contact-61");
    own.press(&mut t, at(1.0, 5.0));
    let current = if replace {
        TextEditingController::with_text("replacement")
    } else {
        old
    };
    t.replace_root(named_field(
        EditableText::new(current.clone(), Rc::clone(&focus)).enabled(replace),
    ));
    if !replace {
        t.replace_root(named_field(EditableText::new(
            current.clone(),
            Rc::clone(&focus),
        )));
    }
    let before = current.caret_byte_offset();
    // A point away from the press: a contact that has not moved from where it went down
    // edits nothing here, retired or not, so the assertion would hold either way.
    own.move_to(&mut t, at(if replace { 40.0 } else { 400.0 }, 5.0));
    assert_eq!(
        current.caret_byte_offset(),
        before,
        "retired contact cannot edit the current document"
    );
    own.cancel(&mut t);
    let next = selection_contact("contact-62");
    next.press(&mut t, at(400.0, 5.0));
    let anchor = current.caret_byte_offset();
    next.move_to(&mut t, at(1.0, 5.0));
    assert!(
        current.caret_byte_offset() < anchor,
        "new contact edits after retirement"
    );
    next.release(&mut t);
    t.finish();
}

#[test]
pub(crate) fn disabling_the_field_retires_its_selection_contact() {
    selection_retarget(false);
}
#[test]
pub(crate) fn replacing_the_controller_retires_the_old_selection_contact() {
    selection_retarget(true);
}

/// What a field asks of the input method is what its text store reports,
/// follows a rebuild that changes any part of it (the Enter key's label as
/// much as the purpose), and is independent of obscuring.
///
/// Red-check: leave `did_update_view` reading the cell without replacing it,
/// and the store keeps reporting the first options after the swap. Comparing
/// only the purpose there is caught by
/// `a_push_platform_is_told_the_focused_fields_status` instead: the platform
/// is not told of a new Enter key label.
/// ```diff
/// src/text/editable_text/view_state.rs
/// -let was_text_input = self.text_input.replace(new_view.text_input);
/// +let was_text_input = self.text_input.get();
/// ```
#[test]
pub(crate) fn the_store_reports_the_text_input_the_field_was_built_with() {
    use flui_platform::text::store::{
        Autofill, Capitalization, Correction, EnterAction, TextInputOptions, TextInputPurpose,
    };
    use flui_widgets::SizedBox;

    let controller = TextEditingController::new();
    let focus = FocusNode::new();
    let field = |text_input, obscured| {
        SizedBox::new(60.0, 30.0).child(
            EditableText::new(controller.clone(), Rc::clone(&focus))
                .text_input(text_input)
                .obscure_text(obscured),
        )
    };
    let email = TextInputOptions::new(TextInputPurpose::Email);
    let mut harness = crate::common::harness::mount_with_ime(field(email, false));
    let _ = focus.request_focus();
    harness.tick();
    let status = |harness: &crate::common::harness::Harness| {
        harness
            .active_text_store()
            .expect("the focused field is the active IME client")
            .status()
    };
    assert_eq!(status(&harness).text_input, email);
    assert!(!status(&harness).protected);

    let asked = TextInputOptions::new(TextInputPurpose::Url)
        .enter_action(EnterAction::Go)
        .capitalization(Capitalization::Sentences)
        .correction(Correction::Suggestions)
        .autofill(Autofill::Username);
    harness.swap_root(field(asked, false));
    harness.tick();
    assert_eq!(status(&harness).text_input, asked, "a rebuild changes it");

    let next = asked.enter_action(EnterAction::Next);
    harness.swap_root(field(next, false));
    harness.tick();
    assert_eq!(
        status(&harness).text_input,
        next,
        "a rebuild that changes only the Enter key's label reaches the store"
    );

    harness.swap_root(field(next, true));
    harness.tick();
    let obscured = status(&harness);
    assert!(obscured.protected, "obscuring protects the field");
    assert_eq!(obscured.text_input, next, "and leaves what it asks alone");
}

/// A push platform reads no store, so it is told the focused field's status
/// as the field attaches and again each time obscuring or what the field
/// asks of the input method changes: what an iOS keyboard turns into secure
/// entry, its layout and its Return key.
///
/// Red-check: drop the observer `attach_entered` installs, and only the
/// attach-time status arrives.
/// ```diff
/// /crates/flui-interaction/src/text_input/mod.rs
/// -calls.run_parking(&self.gate, || store.set_observer(Some(observer)));
/// +drop(observer);
/// ```
#[test]
pub(crate) fn a_push_platform_is_told_the_focused_fields_status() {
    use flui_platform::text::store::{
        EnterAction, TextInputOptions, TextInputPurpose, TextStoreStatus,
    };
    use flui_widgets::SizedBox;

    let controller = TextEditingController::new();
    let focus = FocusNode::new();
    let field = |text_input, obscured| {
        SizedBox::new(60.0, 30.0).child(
            EditableText::new(controller.clone(), Rc::clone(&focus))
                .text_input(text_input)
                .obscure_text(obscured),
        )
    };
    let many = |text_input| {
        SizedBox::new(60.0, 30.0).child(
            EditableText::new(controller.clone(), Rc::clone(&focus))
                .text_input(text_input)
                .obscure_text(false)
                .lines(flui_widgets::FieldLines::many(..)),
        )
    };
    let email = TextInputOptions::new(TextInputPurpose::Email);
    let mut harness = crate::common::harness::mount_with_push_ime(field(email, false));
    harness.tick();
    assert_eq!(harness.field_status_calls(), [], "no field has focus yet");

    let _ = focus.request_focus();
    harness.tick();
    let attached = TextStoreStatus::EDITABLE_SINGLE_LINE.with_text_input(email);
    assert_eq!(
        harness.field_status_calls(),
        [attached],
        "told as it attaches"
    );

    harness.swap_root(field(email, true));
    harness.tick();
    let protected = attached.with_protected(true);
    assert_eq!(
        harness.field_status_calls().last(),
        Some(&protected),
        "obscuring reaches the platform"
    );

    let url = TextInputOptions::new(TextInputPurpose::Url);
    harness.swap_root(field(url, true));
    harness.tick();
    assert_eq!(
        harness.field_status_calls().last(),
        Some(&protected.with_text_input(url)),
        "and so does the purpose"
    );

    let send = url.enter_action(EnterAction::SendMessage);
    harness.swap_root(field(send, true));
    harness.tick();
    assert_eq!(
        harness.field_status_calls().last(),
        Some(&protected.with_text_input(send)),
        "and the Enter key's label"
    );

    harness.swap_root(many(send));
    harness.tick();
    assert_eq!(
        harness.field_status_calls().last(),
        Some(&attached.with_text_input(send).with_single_line(false)),
        "and that it takes many lines"
    );
}

/// Enter on a field whose Enter key says Next moves the focus to the next
/// field, after the submit callback; Previous moves it back; a field whose
/// key names neither keeps the focus. A Next field moves on without a
/// callback, a callback that moved the focus itself keeps it where it put
/// it, and a held Enter's repeats move nothing. Every host delivers the
/// on-screen keyboard's action key as Enter, so the label acts the same
/// everywhere.
///
/// Red-check: drop the focus move from the Enter arm (`Next then Previous`).
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -if moves_focus && focus_node.has_primary_focus() {
/// +if false {
/// ```
/// Red-check: claim Enter only when a callback is set (`Next without a
/// callback`).
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -if callback.is_none() && !moves_focus {
/// +if callback.is_none() {
/// ```
/// Red-check: move without asking whether the field still has the focus (`a
/// callback that moves the focus`).
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -if moves_focus && focus_node.has_primary_focus() {
/// +if moves_focus {
/// ```
/// Red-check: act on a repeat (`a held Enter`).
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -if event.state == KeyState::Down(KeyPress::AutoRepeat) {
/// +if false {
/// ```
#[test]
pub(crate) fn enter_moves_the_focus_as_the_fields_enter_key_says() {
    use std::cell::RefCell;

    use flui_platform::PlatformInput;
    use flui_platform::input::keyboard::NamedKey;
    use flui_platform::text::store::{EnterAction, TextInputOptions};
    use flui_view::ViewExt;
    use flui_widgets::{Column, SizedBox};

    /// What the fields do on submit.
    #[derive(Clone, Copy, Debug)]
    enum Submit {
        /// No callback.
        Nothing,
        /// Record the text.
        Record,
        /// Record the text and move the focus to the field at this index.
        RecordAndFocus(usize),
    }

    let enter = |t: &mut Tester, press: KeyPress| {
        t.platform().deliver(PlatformInput::Keyboard(KeyEvent::new(
            KeyState::Down(press),
            Key::Named(NamedKey::Enter),
            Code::Enter,
            EventTime::from_nanos(1),
        )));
        t.pump();
    };
    let (next, previous, done) = (EnterAction::Next, EnterAction::Previous, EnterAction::Done);
    // (case, each field's Enter label, what submit does, the presses, the
    // field focused after each, the texts submitted)
    type Row = (
        &'static str,
        [EnterAction; 3],
        Submit,
        &'static [KeyPress],
        &'static [usize],
        &'static [&'static str],
    );
    let rows: [Row; 5] = [
        (
            "Next then Previous",
            [next, previous, done],
            Submit::Record,
            &[KeyPress::First, KeyPress::First],
            &[1, 0],
            &["one", "two"],
        ),
        (
            "Done",
            [done, done, done],
            Submit::Record,
            &[KeyPress::First, KeyPress::First],
            &[0, 0],
            &["one", "one"],
        ),
        (
            "Next without a callback",
            [next, done, done],
            Submit::Nothing,
            &[KeyPress::First],
            &[1],
            &[],
        ),
        (
            "a callback that moves the focus",
            [next, done, done],
            Submit::RecordAndFocus(2),
            &[KeyPress::First],
            &[2],
            &["one"],
        ),
        (
            "a held Enter",
            [next, next, done],
            Submit::Nothing,
            &[KeyPress::First, KeyPress::AutoRepeat],
            &[1, 1],
            &[],
        ),
    ];
    for (case, actions, submit, presses, focus_after, submitted_texts) in rows {
        let nodes = [FocusNode::new(), FocusNode::new(), FocusNode::new()];
        let submitted = Rc::new(RefCell::new(Vec::<String>::new()));
        let field = |index: usize, text: &str| {
            let mut editable = EditableText::new(
                TextEditingController::with_text(text),
                Rc::clone(&nodes[index]),
            )
            .semantic_label(["First", "Second", "Third"][index])
            .text_input(TextInputOptions::TEXT.enter_action(actions[index]));
            let submitted = Rc::clone(&submitted);
            match submit {
                Submit::Nothing => {}
                Submit::Record => {
                    editable = editable.on_submitted(move |_ctx, text| {
                        submitted.borrow_mut().push(text.to_owned());
                    });
                }
                Submit::RecordAndFocus(target) => {
                    let target = Rc::clone(&nodes[target]);
                    editable = editable.on_submitted(move |_ctx, text| {
                        submitted.borrow_mut().push(text.to_owned());
                        let _ = target.request_focus();
                    });
                }
            }
            SizedBox::new(60.0, 30.0).child(editable).boxed()
        };
        let form = Column::new(vec![field(0, "one"), field(1, "two"), field(2, "three")]);
        let mut t = Tester::mount_in(form, TestWindow::new(WindowSpec::new(400, 200)));
        let _ = nodes[0].request_focus();
        t.pump();
        for (index, (&press, &focused)) in presses.iter().zip(focus_after).enumerate() {
            enter(&mut t, press);
            assert!(
                nodes[focused].has_primary_focus(),
                "{case}: after press {index} the focus is on field {focused}"
            );
        }
        assert_eq!(
            *submitted.borrow(),
            submitted_texts,
            "{case}: each press submitted the field it was on"
        );
        t.finish();
    }
}

/// The colours of the rectangles the frame paints, in layer order.
fn painted_rect_colors(t: &mut Tester) -> Vec<flui_painting::styling::Color> {
    use flui_painting::DrawOp;
    t.frame()
        .draw_list()
        .commands()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => Some(paint.color),
            _ => None,
        })
        .collect::<Vec<flui_painting::styling::Color>>()
}

/// A field highlights its selection with the nearest `DefaultSelectionStyle`:
/// its active colour while focused, its inactive one after a blur, which
/// keeps the selection; the field's own style wins over the inherited one.
#[test]
pub(crate) fn a_field_highlights_its_selection_with_the_inherited_style() {
    use flui_painting::styling::Color;
    use flui_widgets::{DefaultSelectionStyle, SelectionStyle, SizedBox};
    let inherited = SelectionStyle::new(Color::rgba(200, 0, 0, 128), Color::rgba(0, 200, 0, 64));
    let own = SelectionStyle::new(Color::rgba(0, 0, 200, 128), Color::rgba(90, 90, 0, 64));
    for (field_style, expected) in [(None, inherited), (Some(own), own)] {
        let controller = TextEditingController::with_text("hello world");
        let focus = FocusNode::with_debug_label("highlighted field");
        let mut field = EditableText::new(controller.clone(), Rc::clone(&focus));
        if let Some(style) = field_style {
            field = field.selection_style(style);
        }
        let mut t = Tester::mount_in(
            DefaultSelectionStyle::new(
                inherited,
                SizedBox::new(300.0, 40.0).child(Semantics::new().label("Field").child(field)),
            ),
            TestWindow::new(WindowSpec::new(300, 40)),
        );
        let _ = focus.request_focus();
        controller.set_selection(0, 5);
        t.pump();
        let focused = painted_rect_colors(&mut t);
        assert!(
            focused.contains(&expected.active),
            "a focused field paints the active highlight, painted {focused:?}"
        );
        focus.unfocus();
        t.pump();
        let blurred = painted_rect_colors(&mut t);
        assert_eq!(controller.selection(), 0..5, "a blur keeps the selection");
        assert!(
            blurred.contains(&expected.inactive) && !blurred.contains(&expected.active),
            "a blurred field paints the inactive highlight, painted {blurred:?}"
        );
        t.finish();
    }
}

/// A field lays its line out in the ambient reading direction, as `Text`
/// without one does: under right-to-left the line's base direction is
/// right-to-left and an empty field's caret, its start, sits at the right
/// edge. A flip above a preserved subtree reaches the mounted field through
/// its dependency and moves the caret to the other edge.
///
/// Red-check: lay the editable out left-to-right whatever the ambient
/// direction, and the right-to-left caret stays at the left edge.
/// ```diff
/// src/text/editable_text/field_view.rs
/// -let mut editable = self.build_render_object(crate::Directionality::of_render_object(ctx));
/// +let mut editable = self.build_render_object(TextDirection::Ltr);
/// @@
/// -impact |= render_object.set_text_direction(crate::Directionality::of_render_object(ctx));
/// +impact |= render_object.set_text_direction(TextDirection::Ltr);
/// ```
#[test]
pub(crate) fn a_field_lays_its_line_out_in_the_ambient_direction() {
    use crate::media_query_fields::StaticChild;
    use flui_foundation::TextDirection;
    use flui_view::ViewExt;
    use flui_widgets::Directionality;

    let field = || StaticChild {
        inner: named_field(EditableText::new(
            TextEditingController::new(),
            FocusNode::with_debug_label("directional field"),
        ))
        .boxed(),
    };
    let laid_out = |t: &mut Tester| {
        let (_, laid_out) = t
            .frame()
            .read_all::<RenderEditable, (TextDirection, f64)>(|editable| {
                (editable.text_direction(), editable.caret_offset().dx)
            })
            .into_iter()
            .next()
            .expect("a mounted EditableText always has a RenderEditable");
        laid_out
    };

    let mut t = Tester::mount(Directionality::new(TextDirection::Rtl, field()));
    let (direction, caret_x) = laid_out(&mut t);
    assert_eq!(direction, TextDirection::Rtl);
    assert!(
        caret_x > 700.0,
        "a right-to-left field's empty line starts at its right edge, the caret at {caret_x}"
    );

    t.replace_root(Directionality::new(TextDirection::Ltr, field()));
    let (direction, caret_x) = laid_out(&mut t);
    assert_eq!(direction, TextDirection::Ltr, "the flip reaches the field");
    assert!(
        caret_x < 10.0,
        "a left-to-right field's empty line starts at its left edge, the caret at {caret_x}"
    );
    t.finish();
}

/// A field lays its line out at the alignment it is given, and a rebuild with
/// another moves the caret of the same field: an empty field's caret stands
/// where its line would start, at the right edge for `End`, in the middle for
/// `Center` and at the left edge for `Start`, left to right.
///
/// Red-check: leave the alignment out of the render view's update, and the
/// caret stays at the right edge after the rebuild.
/// ```diff
/// src/text/editable_text/field_view.rs
/// -impact |= render_object.set_text_align(self.text_align);
/// ```
#[test]
pub(crate) fn a_field_lays_its_line_out_at_the_alignment_it_is_given() {
    use flui_painting::typography::TextAlign;

    let controller = TextEditingController::new();
    let focus = FocusNode::with_debug_label("aligned field");
    let field = |align| {
        named_field(EditableText::new(controller.clone(), Rc::clone(&focus)).text_align(align))
    };
    let caret_x = |t: &mut Tester| {
        let (_, (render, x)) = t
            .frame()
            .read_all::<RenderEditable, (TextAlign, f64)>(|editable| {
                (editable.text_align(), editable.caret_offset().dx)
            })
            .into_iter()
            .next()
            .expect("a mounted EditableText always has a RenderEditable");
        (render, x)
    };

    let mut t = Tester::mount(field(TextAlign::End));
    let (align, x) = caret_x(&mut t);
    assert_eq!(align, TextAlign::End);
    assert!(
        x > 700.0,
        "an end-aligned empty line starts at the right edge, the caret at {x}"
    );

    t.replace_root(field(TextAlign::Center));
    let (align, x) = caret_x(&mut t);
    assert_eq!(align, TextAlign::Center, "the rebuild reaches the field");
    assert!(
        (300.0..500.0).contains(&x),
        "a centred empty line starts in the middle, the caret at {x}"
    );

    t.replace_root(field(TextAlign::Start));
    let (_, x) = caret_x(&mut t);
    assert!(
        x < 10.0,
        "a start-aligned empty line starts at the left edge, the caret at {x}"
    );
    t.finish();
}

/// A `RawTextField` and a `RawTextFormField` hand their alignment to the field inside them:
/// end-aligned, an empty field's caret stands at its right edge.
///
/// Red-check: leave the forwarding out of either, and its caret stays at the left.
/// ```diff
/// src/text/text_field.rs
/// -.text_align(view.text_align)
/// ```
/// ```diff
/// src/form/raw_text_form_field.rs
/// -.text_align(input.text_align)
/// ```
#[test]
pub(crate) fn the_raw_fields_pass_their_alignment_on() {
    use flui_painting::typography::TextAlign;
    use flui_view::ViewExt;
    use flui_widgets::{RawTextField, RawTextFormField};

    let fields = [
        RawTextField::new(TextEditingController::new())
            .text_align(TextAlign::End)
            .boxed(),
        RawTextFormField::new(TextEditingController::new())
            .text_align(TextAlign::End)
            .boxed(),
    ];
    for field in fields {
        let mut t = Tester::mount(Semantics::new().label("Field").child(field));
        let (_, x) = t
            .frame()
            .read_all::<RenderEditable, f64>(|editable| editable.caret_offset().dx)
            .into_iter()
            .next()
            .expect("a mounted field always has a RenderEditable");
        assert!(x > 700.0, "the caret stands at the right edge, at {x}");
        t.finish();
    }
}

/// A read-only field tells assistive technology that it is read-only and gives it no way
/// to set its value or replace its selected text, while an editable one offers both; both
/// can be focused.
#[test]
pub(crate) fn a_read_only_field_offers_no_value_to_assistive_technology() {
    use flui_testing::a11y::{Action, Role};

    for read_only in [false, true] {
        let field = EditableText::new(
            TextEditingController::with_text("abc"),
            FocusNode::with_debug_label("field"),
        )
        .read_only(read_only);
        let mut harness = crate::common::harness::mount(field);
        harness.enable_semantics();
        harness.tick();
        let tree = harness.a11y_tree().expect("semantics are on");
        let node = tree.find(Role::TextInput).expect("the field");
        assert_eq!(
            node.raw().is_read_only(),
            read_only,
            "read-only {read_only}"
        );
        for edit in [Action::SetValue, Action::ReplaceSelectedText] {
            assert_eq!(
                node.supports_action(edit),
                !read_only,
                "{edit:?}, read-only {read_only}"
            );
        }
        assert!(
            node.supports_action(Action::Focus),
            "read-only {read_only}: the field can still be focused"
        );
    }
}

/// Left and Right step the caret toward the side of the line they name: in a
/// left-to-right field Left steps toward the text's start, in a right-to-left
/// field, whose start is on the right, toward its end, by character or, with
/// the word modifier, by word; Shift extends the selection the same way. The
/// field is flipped while mounted, so the keys follow its current direction.
///
/// Red-check: map Left with Shift to the step toward the start whatever the direction,
/// and a right-to-left row steps the wrong way.
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -(key == NamedKey::ArrowLeft) == (direction == TextDirection::Ltr);
/// +key == NamedKey::ArrowLeft;
/// ```
/// Red-check: transpose an arm of the key mapping (here the word extensions).
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -(true, true, true) => controller.extend_selection_word_left(),
/// +(true, true, true) => controller.extend_selection_word_right(),
/// ```
#[test]
pub(crate) fn arrow_keys_step_toward_the_side_of_the_line_they_name() {
    use flui_foundation::TextDirection;
    use flui_platform::input::keyboard::NamedKey;
    use flui_widgets::Directionality;

    // Three words of two letters, the field's own way: from the start of the second a character
    // toward the start is over the space, and a word on is the start of the third.
    const LATIN: &str = "ab cd ef";
    const HEBREW: &str = "\u{5D0}\u{5D1} \u{5D2}\u{5D3} \u{5D4}\u{5D5}";
    // How many bytes a letter takes, and where the keys go from the second word.
    let reached = |letter: usize, toward_start: bool, by_word: bool| match (toward_start, by_word) {
        (true, false) => 2 * letter,
        (false, false) => 3 * letter + 1,
        (true, true) => 0,
        (false, true) => 4 * letter + 2,
    };
    let controller = TextEditingController::with_text(LATIN);
    let node = FocusNode::with_debug_label("arrowed field");
    let field = |direction: TextDirection| {
        Directionality::new(
            direction,
            EditableText::new(controller.clone(), Rc::clone(&node)),
        )
    };
    let mut harness = crate::common::harness::mount(field(TextDirection::Ltr));
    let _ = node.request_focus();
    harness.tick();

    for (direction, text, letter) in [
        (TextDirection::Ltr, LATIN, 1),
        (TextDirection::Rtl, HEBREW, 2),
    ] {
        let from = 2 * letter + 1;
        controller.set_text(text);
        harness.swap_root(field(direction));
        harness.tick();
        for (key, code) in [
            (NamedKey::ArrowLeft, Code::ArrowLeft),
            (NamedKey::ArrowRight, Code::ArrowRight),
        ] {
            let toward_start = (key == NamedKey::ArrowLeft) == (direction == TextDirection::Ltr);
            for by_word in [false, true] {
                for shift in [false, true] {
                    let mut modifiers = Modifiers::NONE;
                    if by_word {
                        modifiers |= Modifiers::CONTROL;
                    }
                    if shift {
                        modifiers |= Modifiers::SHIFT;
                    }
                    controller.set_caret_byte_offset(from);
                    let event = KeyEvent::new(
                        KeyState::Down(KeyPress::First),
                        Key::Named(key),
                        code,
                        EventTime::from_nanos(0),
                    )
                    .with_modifiers(modifiers);
                    assert!(
                        harness
                            .focus_manager()
                            .dispatch_key_event(&event)
                            .is_handled()
                    );
                    let to = reached(letter, toward_start, by_word);
                    let expected = if shift {
                        from.min(to)..from.max(to)
                    } else {
                        to..to
                    };
                    assert_eq!(
                        controller.selection(),
                        expected,
                        "{direction:?}, {key:?}, word {by_word}, shift {shift}"
                    );
                }
            }
        }
    }
}

/// `RawTextField` and `RawTextFormField` pass `read_only` on to their field: the field is
/// marked read-only for assistive technology and offers no way to set its value.
#[test]
pub(crate) fn the_raw_fields_pass_read_only_on() {
    use flui_testing::a11y::{Action, Role};
    use flui_view::ViewExt;
    use flui_widgets::{RawTextField, RawTextFormField};

    let named = [
        format!(
            "{:?}",
            RawTextField::new(TextEditingController::new()).read_only(true)
        ),
        format!(
            "{:?}",
            RawTextFormField::new(TextEditingController::new()).read_only(true)
        ),
    ];
    for debug in named {
        assert!(debug.contains("read_only: true"), "{debug}");
    }
    for read_only in [false, true] {
        let fields = [
            RawTextField::new(TextEditingController::with_text("abc"))
                .read_only(read_only)
                .boxed(),
            RawTextFormField::new(TextEditingController::with_text("abc"))
                .read_only(read_only)
                .boxed(),
        ];
        for field in fields {
            let mut harness = crate::common::harness::mount(field);
            harness.enable_semantics();
            harness.tick();
            let tree = harness.a11y_tree().expect("semantics are on");
            let node = tree.find(Role::TextInput).expect("the field");
            assert_eq!(node.raw().is_read_only(), read_only);
            assert_eq!(node.supports_action(Action::SetValue), !read_only);
        }
    }
}

/// Attempting to mount or replace an `EditableText` onto a `FocusNode` already hosted by another
/// live `EditableText` must be refused without mutating the live owner's `can_request_focus` flag
/// or wiping its key handler, and a focus listener panic during `EditableText` attach must retain
/// its `FocusAttachment` so disposing the field detaches the node.
#[test]
pub(crate) fn editable_text_refused_attach_or_replace_preserves_live_owner_and_attach_panic_retains_attachment()
 {
    use std::cell::Cell;

    use flui_view::ViewExt;
    use flui_widgets::{Column, SizedBox};

    // 1. Refused replace_node on EditableText must not disable or wipe the live owner's key
    //    handler or focus.
    {
        let controller_a = TextEditingController::with_text("a");
        let controller_b = TextEditingController::with_text("b");
        let node_a = FocusNode::new();
        let node_b = FocusNode::new();

        let mut harness = crate::common::harness::mount(Column::new(vec![
            SizedBox::new(120.0, 30.0)
                .child(EditableText::new(controller_a.clone(), Rc::clone(&node_a)))
                .boxed(),
            SizedBox::new(120.0, 30.0)
                .child(EditableText::new(controller_b.clone(), Rc::clone(&node_b)))
                .boxed(),
        ]));
        let _ = node_a.request_focus();
        harness.tick();
        assert!(node_a.has_primary_focus(), "setup: field A is focused");

        // Try to replace field B's node with field A's already-hosted node AND enabled=false.
        // BuildOwner catches the refused-replacement panic from EditableText B.
        harness.swap_root(Column::new(vec![
            SizedBox::new(120.0, 30.0)
                .child(EditableText::new(controller_a.clone(), Rc::clone(&node_a)))
                .boxed(),
            SizedBox::new(120.0, 30.0)
                .child(EditableText::new(controller_b, Rc::clone(&node_a)).enabled(false))
                .boxed(),
        ]));
        harness.tick();

        assert!(
            node_a.can_request_focus(),
            "refused EditableText replacement must not disable the live owner's FocusNode"
        );
        assert!(
            node_a.has_primary_focus(),
            "refused EditableText replacement must not steal or clear the live owner's primary focus"
        );
        let handled = harness
            .focus_manager()
            .dispatch_key_event(&character_key_event('z'));
        assert!(
            handled.is_handled(),
            "refused EditableText replacement must not wipe the live owner's key handler"
        );
        assert_eq!(
            controller_a.text(),
            "az",
            "live EditableText must still receive typed input after a refused replacement"
        );
    }

    // 2. Refused initial mount of a second EditableText onto a live node must not disable or
    //    unfocus the live owner in create_state/init_state.
    {
        let controller_a = TextEditingController::with_text("a");
        let controller_b = TextEditingController::with_text("b");
        let node_a = FocusNode::new();

        let mut harness = crate::common::harness::mount(Column::new(vec![
            SizedBox::new(120.0, 30.0)
                .child(EditableText::new(controller_a.clone(), Rc::clone(&node_a)))
                .boxed(),
        ]));
        let _ = node_a.request_focus();
        harness.tick();
        assert!(node_a.has_primary_focus(), "setup: field A is focused");

        harness.swap_root(Column::new(vec![
            SizedBox::new(120.0, 30.0)
                .child(EditableText::new(controller_a, Rc::clone(&node_a)))
                .boxed(),
            SizedBox::new(120.0, 30.0)
                .child(EditableText::new(controller_b, Rc::clone(&node_a)).enabled(false))
                .boxed(),
        ]));
        harness.tick();

        assert!(
            node_a.can_request_focus(),
            "refused EditableText mount must not disable the live owner's FocusNode"
        );
        assert!(
            node_a.has_primary_focus(),
            "refused EditableText mount must not unfocus the live owner"
        );
    }

    // 3. A focus listener panicking during EditableText init_state attach must not leak the node
    //    attached after BuildOwner substitutes ErrorView and disposes the failed element.
    {
        let controller = TextEditingController::with_text("hi");
        let node = FocusNode::new();
        let armed = Rc::new(Cell::new(true));
        let armed_cb = Rc::clone(&armed);
        let _sub = node.subscribe(move || {
            assert!(
                !armed_cb.replace(false),
                "editable attach focus listener boom"
            );
        });
        let _ = node.request_focus();

        let mut harness = crate::common::harness::mount(
            SizedBox::new(120.0, 30.0).child(EditableText::new(controller, Rc::clone(&node))),
        );
        harness.tick();
        assert!(
            !armed.get(),
            "setup: attach focus listener ran and panicked"
        );
        assert!(
            !node.is_attached(),
            "EditableText must retain FocusAttachment on attach listener panic so dispose detaches the node"
        );
    }
}

//! The alternatives of a behavioural widget's gestures (ADR-0216) as a
//! conformance check.
//!
//! [`assert_gesture_alternatives`] mounts a fresh copy of the subject for
//! every path and performs each of its commands through every path the
//! subject's [`GestureAlternatives`] declare:
//!
//! - the gesture itself, from the [`ActionSequence`] the check is given, for
//!   the first command, and again with keyboard focus in the row, so the
//!   focus ring and the revealed control leave its contacts alone;
//! - assistive technology's custom action, found by the name it has there, and
//!   again under reduced motion, both the user's setting and an animator
//!   duration scale of 0, where it must reach the same end state within two
//!   frames, without animation;
//! - each of the command's keys on the running platform, with focus moved
//!   into the row by Tab (and, in a list with roving focus, by its arrow keys);
//! - one pointer: a [`VisibleControl`](Alternative::VisibleControl) pressed
//!   with a mouse, a finger and a virtual (dwell or switch) pointer, and once
//!   just outside its drawn bounds but inside the minimum target; a
//!   [`ContextMenu`](Alternative::ContextMenu) opened by a secondary click of
//!   a mouse and of a virtual pointer, a long press, each of the platform's
//!   menu keys, assistive technology's `ShowContextMenu` and the control focus
//!   reveals (clicked by assistive technology, and pressed with a mouse, a
//!   finger and a virtual pointer at its centre, where nothing may cover it),
//!   the submenus on the way to the command opened from their lines,
//!   and its item chosen by assistive technology and pressed with a mouse and
//!   a virtual pointer; a
//!   [`Companion`](Alternative::Companion) through the node the registered
//!   companion publishes for the command, activated by assistive technology
//!   and pressed with a mouse, a finger and a virtual pointer. That node must
//!   exist, be published and be at least the minimum target; with no companion
//!   registered, or none with a node for the command, the check fails, since
//!   the alternatives claim a path that is not there.
//!
//! Every path must change the subject's model, and to the same value as the
//! reference path (the gesture for the first command, the custom action for
//! the others), leaving the same live-region announcements. Escape with focus
//! in the row must change nothing. No path hovers first, so everything it
//! reaches is reachable without hover.
//!
//! The check reads the menu's items from the semantics tree, so a menu
//! presenter passes only if the items it shows are reachable by assistive
//! technology.

use std::fmt::Debug;
use std::rc::Rc;
use std::time::Duration;

use flui_interaction::gesture::GestureSettings;
use flui_platform::input::keyboard::{Code, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::{EventTime, MotionPreference, SystemPreferences, TargetPlatform};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{ActionSequence, PointerButton, PointerDevice};
use flui_semantics::MinimumTarget;
use flui_view::{BoxedView, View, ViewExt};
use flui_widgets::{
    Alternative, CompanionGap, GestureAlternatives, GestureCommand, ShowContextMenuIntent,
    SingleActivator,
};

use crate::a11y::{A11yNode, A11yTree, Action, ActionData, ActionRequest, NodeId, Role, TreeId};
use crate::scenario::gesture::{Gesture, Pointer};
use crate::scenario::{TestWindow, Tester, WindowSpec};

/// Long enough for every built-in long-press timeout.
const HOLD: Duration = Duration::from_millis(1_000);
/// How long a path's effects are given to settle: slides, collapses and
/// deferred deliveries.
const SETTLE: Duration = Duration::from_secs(2);
/// More Tab presses than any subject has stops before its row.
const MAX_TABS: usize = 32;
/// Frames a path has under reduced motion: the action's own and one for a
/// delivery deferred to the next frame. Reduced motion settles an animation
/// at its next tick, so anything slower is an animation that kept playing.
const REDUCED_FRAMES: usize = 2;

/// One mounted copy of the subject: its tree, the alternatives it mounts and
/// a reading of its model.
pub struct AlternativesSubject<M> {
    view: BoxedView,
    alternatives: GestureAlternatives,
    model: Rc<dyn Fn() -> M>,
}

impl<M> AlternativesSubject<M> {
    /// `view` mounts `alternatives`; `model` reads the state its commands
    /// change.
    pub fn new(
        view: impl View,
        alternatives: &GestureAlternatives,
        model: impl Fn() -> M + 'static,
    ) -> Self {
        Self {
            view: view.boxed(),
            alternatives: alternatives.clone(),
            model: Rc::new(model),
        }
    }
}

impl<M> std::fmt::Debug for AlternativesSubject<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlternativesSubject")
            .field("alternatives", &self.alternatives)
            .finish_non_exhaustive()
    }
}

impl<M> std::fmt::Debug for GestureAlternativesCheck<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GestureAlternativesCheck")
            .field("name", &self.name)
            .field("window", &self.window)
            .field("gesture", &self.gesture)
            .finish_non_exhaustive()
    }
}

/// What [`assert_gesture_alternatives`] checks: how to mount the subject,
/// in which window, and the gesture that performs its first command.
pub struct GestureAlternativesCheck<M> {
    name: String,
    window: WindowSpec,
    gesture: ActionSequence,
    mount: Rc<dyn Fn() -> AlternativesSubject<M>>,
}

impl<M> GestureAlternativesCheck<M> {
    /// Check the subject `mount` builds afresh for each path, alone in
    /// `window`, whose gesture `gesture` performs its first command.
    pub fn new(
        name: impl Into<String>,
        window: WindowSpec,
        gesture: ActionSequence,
        mount: impl Fn() -> AlternativesSubject<M> + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            window,
            gesture,
            mount: Rc::new(mount),
        }
    }
}

/// The platform whose conventions every path follows: the neutral one, so
/// the keys a check drives never depend on the machine that runs it.
const PLATFORM: TargetPlatform = TargetPlatform::Unknown;

/// What one path left behind.
#[derive(Debug, PartialEq)]
struct Outcome<M> {
    model: M,
    announcements: Vec<String>,
}

/// Run every path of every command of the subject.
///
/// # Panics
///
/// With every path that did not perform its command, performed it with a
/// different effect or announcement, needed hover, or could not find what the
/// alternatives declare; and if Escape changed the model.
#[track_caller]
pub fn assert_gesture_alternatives<M: PartialEq + Debug + 'static>(
    check: &GestureAlternativesCheck<M>,
) {
    let mut run = Run {
        check,
        failures: Vec::new(),
    };
    run.all();
    assert!(
        run.failures.is_empty(),
        "{}: gesture alternatives do not conform:\n{}",
        check.name,
        run.failures.join("\n")
    );
}

struct Run<'a, M> {
    check: &'a GestureAlternativesCheck<M>,
    failures: Vec<String>,
}

/// A mounted copy, its model reading and the initial model.
struct MountedCopy<M> {
    t: Tester,
    alternatives: GestureAlternatives,
    model: Rc<dyn Fn() -> M>,
}

impl<M> MountedCopy<M> {
    /// The path is over: what it left was read, and the screen of a subject is its own test's to
    /// audit.
    fn end(self) {
        self.t
            .finish_unchecked("the check reads the model a path left, not the screen");
    }
}

impl<M: PartialEq + Debug + 'static> Run<'_, M> {
    fn all(&mut self) {
        let probe = self.mount();
        let initial = (probe.model)();
        let commands: Vec<(String, GestureCommand, Vec<SingleActivator>)> = probe
            .alternatives
            .named_commands()
            .map(|(name, command)| (name, command.clone(), command.keys(PLATFORM).collect()))
            .collect();
        let pointer = match probe.alternatives.alternative() {
            Alternative::VisibleControl(_) => PointerPath::Controls,
            Alternative::ContextMenu(_) => PointerPath::Menu,
            Alternative::Companion(_) => PointerPath::Companion,
        };
        probe.end();

        for (index, (label, command, keys)) in commands.iter().enumerate() {
            let reference = if index == 0 {
                let mut mounted_copy = self.mount();
                mounted_copy.t.perform(&self.check.gesture);
                let reference = ("gesture", Self::settle(mounted_copy));
                // What keyboard focus draws over the row must not catch the
                // gesture's contacts.
                let path = "the gesture, with keyboard focus in the row";
                if let Some(outcome) = self.path(label, path, |run, mounted_copy| {
                    Self::focus_row(mounted_copy, label)?;
                    mounted_copy.t.perform(&run.check.gesture);
                    Some(())
                }) {
                    self.compare(label, &reference, (path, outcome), &initial);
                }
                Some(reference)
            } else {
                None
            };
            let assistive = self.path(label, "assistive technology", |_, mounted_copy| {
                Self::invoke_custom_action(mounted_copy, label)
            });
            let reference = match (reference, assistive) {
                (Some(reference), assistive) => {
                    if let Some(outcome) = assistive {
                        self.compare(
                            label,
                            &reference,
                            ("assistive technology", outcome),
                            &initial,
                        );
                    }
                    reference
                }
                (None, Some(assistive)) => ("assistive technology", assistive),
                (None, None) => continue,
            };
            self.require_change(label, &reference, &initial);
            self.reduced_motion_paths(label, &reference, &initial);

            for key in keys {
                let path = format!("key {key:?}");
                if let Some(outcome) = self.path(label, &path, |_, mounted_copy| {
                    Self::focus_row(mounted_copy, label)?;
                    press(mounted_copy, key);
                    Some(())
                }) {
                    self.compare(label, &reference, (&path, outcome), &initial);
                }
            }

            match pointer {
                PointerPath::Controls => self.control_paths(label, &reference, &initial),
                PointerPath::Menu => self.menu_paths(label, &reference, &initial),
                PointerPath::Companion => self.companion_paths(command, &reference, &initial),
            }
        }

        self.escape_changes_nothing(commands.first().map(|(label, ..)| label.as_str()), &initial);
    }

    fn mount(&self) -> MountedCopy<M> {
        let subject = (self.check.mount)();
        let view = flui_view::environment::PlatformConvention::new(PLATFORM, subject.view);
        let mut t = Tester::mount_in(view, TestWindow::new(self.check.window));
        t.pump();
        MountedCopy {
            t,
            alternatives: subject.alternatives,
            model: subject.model,
        }
    }

    /// Mount, run `act`, settle; `None` (with a failure recorded by `act`)
    /// when the path could not be driven.
    fn path(
        &mut self,
        label: &str,
        path: &str,
        act: impl FnOnce(&mut Self, &mut MountedCopy<M>) -> Option<()>,
    ) -> Option<Outcome<M>> {
        let mut mounted_copy = self.mount();
        if act(self, &mut mounted_copy).is_none() {
            self.failures.push(format!(
                "  - {label:?} by {path}: the path could not be driven"
            ));
            return None;
        }
        Some(Self::settle(mounted_copy))
    }

    fn settle(mut mounted_copy: MountedCopy<M>) -> Outcome<M> {
        let step = Duration::from_millis(16);
        let mut elapsed = Duration::ZERO;
        while elapsed < SETTLE {
            mounted_copy.t.pump_for(step);
            elapsed += step;
        }
        let outcome = Self::outcome(&mut mounted_copy);
        mounted_copy.end();
        outcome
    }

    /// The model and the live-region announcements as they are now.
    fn outcome(mounted_copy: &mut MountedCopy<M>) -> Outcome<M> {
        Outcome {
            model: (mounted_copy.model)(),
            announcements: tree(mounted_copy)
                .nodes()
                .filter(|node| node.live().is_some())
                .filter_map(|node| node.label().map(str::to_owned))
                .collect(),
        }
    }

    /// Under reduced motion, from the user's setting or from an animator
    /// duration scale of 0 (Android's), the custom action reaches the
    /// reference's end state within [`REDUCED_FRAMES`]: no animation plays
    /// before the model changes.
    fn reduced_motion_paths(&mut self, label: &str, reference: &(&str, Outcome<M>), initial: &M) {
        let sources = [
            ("reduced motion", MotionPreference::Reduce),
            (
                "an animator duration scale of 0",
                MotionPreference::from_duration_scale(0.0)
                    .expect("BUG: a zero duration scale is a valid observation"),
            ),
        ];
        for (source, motion) in sources {
            let path = format!("assistive technology under {source}");
            let mut mounted_copy = self.mount();
            mounted_copy
                .t
                .platform()
                .set_system_preferences(SystemPreferences::default().with_motion(motion));
            mounted_copy.t.pump();
            if Self::invoke_custom_action(&mut mounted_copy, label).is_none() {
                self.failures.push(format!(
                    "  - {label:?} by {path}: the path could not be driven"
                ));
                continue;
            }
            for _ in 0..REDUCED_FRAMES {
                mounted_copy.t.pump_for(Duration::from_millis(16));
            }
            let outcome = Self::outcome(&mut mounted_copy);
            self.compare(label, reference, (&path, outcome), initial);
            mounted_copy.end();
        }
    }

    fn require_change(&mut self, label: &str, (path, outcome): &(&str, Outcome<M>), initial: &M) {
        if outcome.model == *initial {
            self.failures.push(format!(
                "  - {label:?} by {path}: the model did not change from {initial:?}"
            ));
        }
    }

    fn compare(
        &mut self,
        label: &str,
        (reference_path, reference): &(&str, Outcome<M>),
        (path, outcome): (&str, Outcome<M>),
        initial: &M,
    ) {
        if outcome.model == *initial {
            self.failures.push(format!(
                "  - {label:?} by {path}: the model did not change from {initial:?}"
            ));
        } else if outcome.model != reference.model {
            self.failures.push(format!(
                "  - {label:?} by {path}: the model is {:?}, by {reference_path} {:?}",
                outcome.model, reference.model
            ));
        }
        if outcome.announcements != reference.announcements {
            self.failures.push(format!(
                "  - {label:?} by {path}: announced {:?}, by {reference_path} {:?}",
                outcome.announcements, reference.announcements
            ));
        }
    }

    fn invoke_custom_action(mounted_copy: &mut MountedCopy<M>, label: &str) -> Option<()> {
        let (target, id) = {
            let tree = tree(mounted_copy);
            tree.nodes().find_map(|node| {
                node.raw()
                    .custom_actions()
                    .iter()
                    .find(|action| action.description == label)
                    .map(|action| (node.id(), action.id))
            })?
        };
        mounted_copy
            .t
            .platform()
            .accessibility_action(request(
                Action::CustomAction,
                target,
                Some(ActionData::CustomAction(id)),
            ))
            .ok()?;
        Some(())
    }

    /// Move focus to the node offering `label` as a custom action: by Tab,
    /// and when no Tab stop offers it, by the arrow keys from each stop, as
    /// a list or grid with roving focus is entered once and walked by its
    /// arrows, onto the first node that offers it, the one the assistive
    /// path invokes.
    fn focus_row(mounted_copy: &mut MountedCopy<M>, label: &str) -> Option<()> {
        for _ in 0..MAX_TABS {
            press(mounted_copy, &SingleActivator::named(NamedKey::Tab));
            mounted_copy.t.pump();
            if Self::focus_offers(mounted_copy, label) {
                return Some(());
            }
        }
        let target = tree(mounted_copy)
            .nodes()
            .find(|node| offers(node, label))?
            .id();
        for _ in 0..MAX_TABS {
            press(mounted_copy, &SingleActivator::named(NamedKey::Tab));
            mounted_copy.t.pump();
            if Self::walk_to(mounted_copy, target) {
                return Some(());
            }
        }
        None
    }

    /// Walk focus from where it is to `target` with the arrow keys: along a
    /// row of a grid to its end, down a row, back along that row, and so on,
    /// which in a list (whose cross-axis arrows move nothing) walks it down.
    fn walk_to(mounted_copy: &mut MountedCopy<M>, target: NodeId) -> bool {
        let mut along = NamedKey::ArrowRight;
        for _ in 0..MAX_TABS {
            for _ in 0..MAX_TABS {
                let at = Self::focused(mounted_copy);
                if at == Some(target) {
                    return true;
                }
                press(mounted_copy, &SingleActivator::named(along));
                mounted_copy.t.pump();
                if Self::focused(mounted_copy) == at {
                    break;
                }
            }
            let at = Self::focused(mounted_copy);
            press(mounted_copy, &SingleActivator::named(NamedKey::ArrowDown));
            mounted_copy.t.pump();
            if Self::focused(mounted_copy) == at {
                return false;
            }
            along = match along {
                NamedKey::ArrowRight => NamedKey::ArrowLeft,
                _ => NamedKey::ArrowRight,
            };
        }
        false
    }

    /// Whether the focused node offers `label` as a custom action.
    fn focus_offers(mounted_copy: &mut MountedCopy<M>, label: &str) -> bool {
        tree(mounted_copy)
            .focus()
            .is_some_and(|node| offers(&node, label))
    }

    /// The focused node.
    fn focused(mounted_copy: &mut MountedCopy<M>) -> Option<NodeId> {
        tree(mounted_copy).focus().map(|node| node.id())
    }

    fn control_paths(&mut self, label: &str, reference: &(&str, Outcome<M>), initial: &M) {
        let min_target = minimum_target().get();
        for device in DEVICES {
            let path = format!("its control, pressed with {device:?}");
            if let Some(outcome) = self.path(label, &path, |_, mounted_copy| {
                let center = control_center(mounted_copy, label)?;
                mounted_copy.t.perform(&tap(device, center));
                Some(())
            }) {
                self.compare(label, reference, (&path, outcome), initial);
            }
        }
        // The minimum target, not the drawn bounds, is what a finger has to
        // hit (WCAG 2.2, 2.5.8): touch it just outside its drawn bounds, on
        // the side away from the content, inside the minimum target.
        let path = "its control, touched beside its drawn bounds";
        let mut drawn_large_enough = false;
        let outcome = self.path(label, path, |_, mounted_copy| {
            let bounds = control_bounds(mounted_copy, label)?;
            let row = row_center(mounted_copy, label)?;
            let center = center_of(bounds);
            let reach = min_target / 2.0 - 1.0;
            let beside = if bounds.y1 - bounds.y0 < min_target {
                LogicalPoint::new(center.x, center.y + reach)
            } else if bounds.x1 - bounds.x0 < min_target {
                let away = if center.x >= row.x { reach } else { -reach };
                LogicalPoint::new(center.x + away, center.y)
            } else {
                drawn_large_enough = true;
                return Some(());
            };
            mounted_copy.t.perform(&tap(PointerDevice::Touch, beside));
            Some(())
        });
        if !drawn_large_enough && let Some(outcome) = outcome {
            self.compare(label, reference, (path, outcome), initial);
        }
    }

    /// The command through the node a registered companion publishes for it.
    fn companion_paths(
        &mut self,
        command: &GestureCommand,
        reference: &(&str, Outcome<M>),
        initial: &M,
    ) {
        let label = command.label();
        let mut probe = self.mount();
        let bounds = companion_node(&mut probe, command)
            .and_then(|node| node_bounds(&mut probe, node).ok_or(CompanionFailure::Unplaced));
        probe.end();
        let bounds = match bounds {
            Ok(bounds) => bounds,
            Err(failure) => {
                self.failures.push(format!(
                    "  - {label:?}: the alternatives declare a companion, but {failure}"
                ));
                return;
            }
        };
        let minimum = minimum_target();
        if !minimum.admits(bounds.x1 - bounds.x0, bounds.y1 - bounds.y0) {
            self.failures.push(format!(
                "  - {label:?}: its companion's node is {}×{}, under the {} minimum target",
                bounds.x1 - bounds.x0,
                bounds.y1 - bounds.y0,
                minimum.get()
            ));
        }
        for device in DEVICES {
            let path = format!("its companion's node, pressed with {device:?}");
            if let Some(outcome) = self.path(label, &path, |_, mounted_copy| {
                let node = companion_node(mounted_copy, command).ok()?;
                let center = center_of(node_bounds(mounted_copy, node)?);
                mounted_copy.t.perform(&tap(device, center));
                Some(())
            }) {
                self.compare(label, reference, (&path, outcome), initial);
            }
        }
        let path = "its companion's node, clicked by assistive technology";
        if let Some(outcome) = self.path(label, path, |_, mounted_copy| {
            let node = companion_node(mounted_copy, command).ok()?;
            mounted_copy
                .t
                .platform()
                .accessibility_action(request(Action::Click, node, None))
                .ok()?;
            Some(())
        }) {
            self.compare(label, reference, (path, outcome), initial);
        }
    }

    fn menu_paths(&mut self, label: &str, reference: &(&str, Outcome<M>), initial: &M) {
        let mut openers: Vec<(String, Opener)> = vec![
            (
                "a secondary click".to_owned(),
                Opener::SecondaryClick(PointerDevice::Mouse),
            ),
            (
                "a virtual pointer's secondary press".to_owned(),
                Opener::SecondaryClick(PointerDevice::Virtual),
            ),
            ("a long press".to_owned(), Opener::LongPress),
            ("ShowContextMenu".to_owned(), Opener::Assistive),
            (
                "the control focus reveals".to_owned(),
                Opener::RevealedControl(None),
            ),
        ];
        for device in DEVICES {
            openers.push((
                format!("the control focus reveals, pressed with {device:?}"),
                Opener::RevealedControl(Some(device)),
            ));
        }
        for key in ShowContextMenuIntent::default_keys(PLATFORM) {
            openers.push((format!("the menu key {key:?}"), Opener::Key(key)));
        }
        for (name, opener) in &openers {
            let path = format!("its menu, opened by {name}, item chosen by assistive technology");
            if let Some(outcome) = self.path(label, &path, |run, mounted_copy| {
                run.open_menu(mounted_copy, label, opener)?;
                let target = open_submenus(mounted_copy, label)?;
                mounted_copy
                    .t
                    .platform()
                    .accessibility_action(request(Action::Click, target, None))
                    .ok()?;
                Some(())
            }) {
                self.compare(label, reference, (&path, outcome), initial);
            }
        }
        for device in [PointerDevice::Mouse, PointerDevice::Virtual] {
            let path =
                format!("its menu, opened by a secondary press, item pressed with {device:?}");
            if let Some(outcome) = self.path(label, &path, |run, mounted_copy| {
                run.open_menu(mounted_copy, label, &Opener::SecondaryClick(device))?;
                let target = open_submenus(mounted_copy, label)?;
                let center = {
                    let tree = tree(mounted_copy);
                    let node = tree.nodes().find(|node| node.id() == target)?;
                    center_of(tree.window_bounds(&node)?)
                };
                mounted_copy.t.perform(&tap(device, center));
                Some(())
            }) {
                self.compare(label, reference, (&path, outcome), initial);
            }
        }
    }

    fn open_menu(
        &mut self,
        mounted_copy: &mut MountedCopy<M>,
        label: &str,
        opener: &Opener,
    ) -> Option<()> {
        match opener {
            Opener::SecondaryClick(device) => {
                let center = row_center(mounted_copy, label)?;
                mounted_copy
                    .t
                    .perform(&press_at(*device, center, PointerButton::Secondary, PRESS));
            }
            Opener::LongPress => {
                let center = row_center(mounted_copy, label)?;
                let press = press_at(PointerDevice::Touch, center, PointerButton::Primary, HOLD);
                mounted_copy.t.perform(&press);
            }
            Opener::Assistive => {
                // The row offering the command: in a list, every row has a
                // menu, and only some offer a given move.
                let target = {
                    let tree = tree(mounted_copy);
                    let opens = |node: &A11yNode<'_>| node.supports_action(Action::ShowContextMenu);
                    tree.nodes()
                        .find(|node| opens(node) && offers(node, label))
                        .or_else(|| tree.nodes().find(opens))?
                        .id()
                };
                mounted_copy
                    .t
                    .platform()
                    .accessibility_action(request(Action::ShowContextMenu, target, None))
                    .ok()?;
            }
            Opener::Key(key) => {
                Self::focus_row(mounted_copy, label)?;
                press(mounted_copy, key);
            }
            Opener::RevealedControl(device) => {
                let before: Vec<String> = buttons(mounted_copy);
                Self::focus_row(mounted_copy, label)?;
                let (revealed, bounds) = {
                    let tree = tree(mounted_copy);
                    let node = tree.nodes().find(|node| {
                        node.role() == Role::Button
                            && node
                                .label()
                                .is_some_and(|label| !before.iter().any(|seen| seen == label))
                    })?;
                    (node.id(), tree.window_bounds(&node)?)
                };
                let minimum = minimum_target();
                if !minimum.admits(bounds.x1 - bounds.x0, bounds.y1 - bounds.y0) {
                    self.failures.push(format!(
                        "  - {label:?}: the control focus reveals is {}×{}, under the {} minimum target",
                        bounds.x1 - bounds.x0,
                        bounds.y1 - bounds.y0,
                        minimum.get()
                    ));
                }
                match device {
                    // Pressed at its centre, which is where nothing else may
                    // cover it (WCAG 2.2, 2.4.11).
                    Some(device) => mounted_copy.t.perform(&tap(*device, center_of(bounds))),
                    None => {
                        mounted_copy
                            .t
                            .platform()
                            .accessibility_action(request(Action::Click, revealed, None))
                            .ok()?;
                    }
                }
            }
        }
        mounted_copy.t.pump_for(Duration::from_millis(16));
        mounted_copy.t.pump();
        Some(())
    }

    fn escape_changes_nothing(&mut self, label: Option<&str>, initial: &M) {
        let Some(label) = label else {
            return;
        };
        if let Some(outcome) = self.path(label, "Escape", |_, mounted_copy| {
            Self::focus_row(mounted_copy, label)?;
            press(mounted_copy, &SingleActivator::named(NamedKey::Escape));
            Some(())
        }) && outcome.model != *initial
        {
            self.failures.push(format!(
                "  - Escape in the row changed the model to {:?}: Escape is never destructive",
                outcome.model
            ));
        }
    }
}

/// Which kind of single-pointer alternative the subject declares.
#[derive(Clone, Copy)]
enum PointerPath {
    Controls,
    Menu,
    Companion,
}

/// How a menu path opens the menu.
enum Opener {
    /// The secondary button of a mouse or a virtual pointer, on the row.
    SecondaryClick(PointerDevice),
    LongPress,
    Assistive,
    Key(SingleActivator),
    /// The control keyboard focus in the row reveals, clicked by assistive
    /// technology, or pressed with a pointer.
    RevealedControl(Option<PointerDevice>),
}

/// How long a press of a path is down.
const PRESS: Duration = Duration::from_millis(16);

/// The devices a control, a companion's node and a revealed control are pressed with: a mouse, a
/// finger, and a dwell or switch device reporting its own kind (ADR-0216 §3).
const DEVICES: [PointerDevice; 3] = [
    PointerDevice::Mouse,
    PointerDevice::Touch,
    PointerDevice::Virtual,
];

/// `button` of `device` pressed at `at` for `held`, and let go.
fn press_at(
    device: PointerDevice,
    at: LogicalPoint,
    button: PointerButton,
    held: Duration,
) -> ActionSequence {
    let pointer = Pointer::new(device, at)
        .press(button)
        .hold(held)
        .release(button);
    Gesture::new().pointer(pointer).build()
}

fn tap(device: PointerDevice, at: LogicalPoint) -> ActionSequence {
    press_at(device, at, PointerButton::Primary, PRESS)
}

fn tree<M>(mounted_copy: &mut MountedCopy<M>) -> A11yTree {
    mounted_copy.t.platform().accessibility_tree()
}

/// Why a companion has no node to activate for a command.
#[derive(Debug, thiserror::Error)]
enum CompanionFailure {
    #[error("{0}")]
    Gap(#[from] CompanionGap),
    #[error("the node it named is not in the published accessibility tree")]
    Unpublished,
    #[error("it named {0} nodes for one command")]
    Ambiguous(usize),
    #[error("the node it named has no bounds in the window")]
    Unplaced,
}

/// The published node the companion registered on `mounted_copy`'s link names for
/// `command`.
fn companion_node<M>(
    mounted_copy: &mut MountedCopy<M>,
    command: &GestureCommand,
) -> Result<NodeId, CompanionFailure> {
    let Alternative::Companion(spec) = mounted_copy.alternatives.alternative() else {
        unreachable!("BUG: only a companion's alternatives are asked for a companion's node");
    };
    let anchor = spec.node_for(command)?;
    let named = mounted_copy
        .t
        .platform()
        .accessibility_nodes_named_by(&anchor);
    let published = tree(mounted_copy);
    let [node] = named.as_slice() else {
        return Err(if named.is_empty() {
            CompanionFailure::Unpublished
        } else {
            CompanionFailure::Ambiguous(named.len())
        });
    };
    if published.nodes().any(|candidate| candidate.id() == *node) {
        Ok(*node)
    } else {
        Err(CompanionFailure::Unpublished)
    }
}

fn node_bounds<M>(
    mounted_copy: &mut MountedCopy<M>,
    node: NodeId,
) -> Option<crate::a11y::A11yRect> {
    let tree = tree(mounted_copy);
    let node = tree.nodes().find(|candidate| candidate.id() == node)?;
    tree.window_bounds(&node)
}

/// The minimum target a control and its companions are held to: the default
/// gesture settings' extent, the neutral platform's touch preset. Every path
/// presses with a finger as well as a mouse and a virtual pointer, so the check
/// holds each target to what a finger needs. `audit.screen` judges another
/// minimum, its window's for the platform's primary pointer (a mouse on a
/// desktop platform, whose presets ask less than a finger's); both compare
/// through [`MinimumTarget::admits`].
fn minimum_target() -> MinimumTarget {
    MinimumTarget::try_new(GestureSettings::default().min_target())
        .expect("BUG: the default gesture settings' minimum target is finite and positive")
}

fn request(action: Action, target: NodeId, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: target,
        data,
    }
}

/// Press and release `activator`'s key with its modifiers; on-release
/// activators match the release.
fn press<M>(mounted_copy: &mut MountedCopy<M>, activator: &SingleActivator) {
    for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
        let event = KeyEvent::new(
            state,
            activator.trigger().clone(),
            Code::Unidentified,
            EventTime::from_nanos(0),
        )
        .with_modifiers(activator.modifiers());
        let _ = mounted_copy.t.platform().key(event);
    }
}

fn is_menu_item(role: Role) -> bool {
    matches!(role, Role::MenuItem | Role::MenuItemCheckBox | Role::Button)
}

fn buttons<M>(mounted_copy: &mut MountedCopy<M>) -> Vec<String> {
    tree(mounted_copy)
        .nodes()
        .filter(|node| node.role() == Role::Button)
        .filter_map(|node| node.label().map(str::to_owned))
        .collect()
}

/// Open the submenus on the way to the command named `name` from the open menu,
/// as assistive technology does, and answer its line: "Export, CSV" is "CSV" in
/// the submenu "Export". Each part of the name is looked for in the menu the
/// one before it opened, since the menus over it may have a line of that name.
fn open_submenus<M>(mounted_copy: &mut MountedCopy<M>, name: &str) -> Option<NodeId> {
    let mut label = name;
    let mut behind: Vec<NodeId> = Vec::new();
    loop {
        let submenu = {
            let tree = tree(mounted_copy);
            let lines = || {
                let lines = tree.nodes().filter(|node| is_menu_item(node.role()));
                lines.filter(|node| !behind.contains(&node.id()))
            };
            let named = |node: &A11yNode<'_>| {
                node.label() == Some(label) && node.supports_action(Action::Click)
            };
            if let Some(line) = lines().find(named) {
                return Some(line.id());
            }
            let (submenu, rest) = lines().find_map(|node| {
                let is_closed = node.raw().is_expanded() == Some(false);
                let rest = label.strip_prefix(node.label()?)?.strip_prefix(", ")?;
                is_closed.then(|| (node.id(), rest))
            })?;
            label = rest;
            let passed: Vec<NodeId> = lines().map(|node| node.id()).collect();
            behind.extend(passed);
            submenu
        };
        (mounted_copy.t)
            .platform()
            .accessibility_action(request(Action::Click, submenu, None))
            .ok()?;
        mounted_copy.t.pump_for(Duration::from_millis(16));
        mounted_copy.t.pump();
    }
}

fn center_of(rect: crate::a11y::A11yRect) -> LogicalPoint {
    LogicalPoint::new(
        f64::midpoint(rect.x0, rect.x1),
        f64::midpoint(rect.y0, rect.y1),
    )
}

/// Whether `node` offers `label` as a custom action.
fn offers(node: &A11yNode<'_>, label: &str) -> bool {
    node.raw()
        .custom_actions()
        .iter()
        .any(|action| action.description == label)
}

/// The window rect of the node offering `label` as a custom action: the row.
fn row_center<M>(mounted_copy: &mut MountedCopy<M>, label: &str) -> Option<LogicalPoint> {
    let tree = tree(mounted_copy);
    let row = tree.nodes().find(|node| offers(node, label))?;
    Some(center_of(tree.window_bounds(&row)?))
}

fn control_bounds<M>(
    mounted_copy: &mut MountedCopy<M>,
    label: &str,
) -> Option<crate::a11y::A11yRect> {
    let tree = tree(mounted_copy);
    let node = tree.find_by_role_and_label(Role::Button, label).ok()?;
    tree.window_bounds(&node)
}

fn control_center<M>(mounted_copy: &mut MountedCopy<M>, label: &str) -> Option<LogicalPoint> {
    control_bounds(mounted_copy, label).map(center_of)
}

//! The alternatives of a behavioural widget's gestures (ADR-0216) as a
//! conformance check.
//!
//! [`assert_gesture_alternatives`] mounts a fresh copy of the subject for
//! every path and performs each of its commands through every path the
//! subject's [`GestureAlternatives`] declare:
//!
//! - the gesture itself, from the [`PointerScript`] the check is given, for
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

use flui_foundation::geometry::Offset;
use flui_interaction::gesture::GestureSettings;
use flui_platform::input::keyboard::{Code, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::PointerButton;
use flui_platform::{
    EventTime, MotionPreference, SystemPreferences, TargetPlatform, input::pointer::DeviceId,
};
use flui_rendering::constraints::BoxConstraints;
use flui_semantics::MinimumTarget;
use flui_view::{BoxedView, View, ViewExt};
use flui_widgets::{
    Alternative, CompanionGap, GestureAlternatives, GestureCommand, ShowContextMenuIntent,
    SingleActivator,
};

use crate::a11y::{A11yNode, A11yTree, Action, ActionData, ActionRequest, NodeId, Role, TreeId};
use crate::replay::{MouseScript, PointerScript, TouchScript, VirtualScript};
use crate::widgets::{LaidOut, lay_out};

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
            .field("constraints", &self.constraints)
            .field("gesture", &self.gesture.name())
            .finish_non_exhaustive()
    }
}

/// What [`assert_gesture_alternatives`] checks: how to mount the subject,
/// under which constraints, and the gesture that performs its first command.
pub struct GestureAlternativesCheck<M> {
    name: String,
    constraints: BoxConstraints,
    gesture: PointerScript,
    mount: Rc<dyn Fn() -> AlternativesSubject<M>>,
}

impl<M> GestureAlternativesCheck<M> {
    /// Check the subject `mount` builds afresh for each path, laid out under
    /// `constraints`, whose gesture `gesture` performs its first command.
    pub fn new(
        name: impl Into<String>,
        constraints: BoxConstraints,
        gesture: PointerScript,
        mount: impl Fn() -> AlternativesSubject<M> + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            constraints,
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
struct Mounted<M> {
    laid: LaidOut,
    alternatives: GestureAlternatives,
    model: Rc<dyn Fn() -> M>,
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
        drop(probe);

        for (index, (label, command, keys)) in commands.iter().enumerate() {
            let reference = if index == 0 {
                let mut mounted = self.mount();
                mounted.laid.replay(&self.check.gesture);
                let reference = ("gesture", Self::settle(&mut mounted));
                // What keyboard focus draws over the row must not catch the
                // gesture's contacts.
                let path = "the gesture, with keyboard focus in the row";
                if let Some(outcome) = self.path(label, path, |run, mounted| {
                    Self::focus_row(mounted, label)?;
                    mounted.laid.replay(&run.check.gesture);
                    Some(())
                }) {
                    self.compare(label, &reference, (path, outcome), &initial);
                }
                Some(reference)
            } else {
                None
            };
            let assistive = self.path(label, "assistive technology", |_, mounted| {
                Self::invoke_custom_action(mounted, label)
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
                if let Some(outcome) = self.path(label, &path, |_, mounted| {
                    Self::focus_row(mounted, label)?;
                    press(mounted, key);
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

    fn mount(&self) -> Mounted<M> {
        let subject = (self.check.mount)();
        let mut laid = lay_out(
            flui_view::environment::PlatformConvention::new(PLATFORM, subject.view),
            self.check.constraints,
        );
        laid.enable_semantics();
        laid.pump();
        Mounted {
            laid,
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
        act: impl FnOnce(&mut Self, &mut Mounted<M>) -> Option<()>,
    ) -> Option<Outcome<M>> {
        let mut mounted = self.mount();
        if act(self, &mut mounted).is_none() {
            self.failures.push(format!(
                "  - {label:?} by {path}: the path could not be driven"
            ));
            return None;
        }
        Some(Self::settle(&mut mounted))
    }

    fn settle(mounted: &mut Mounted<M>) -> Outcome<M> {
        let step = Duration::from_millis(16);
        let mut elapsed = Duration::ZERO;
        while elapsed < SETTLE {
            mounted.laid.pump_for(step);
            elapsed += step;
        }
        Self::outcome(mounted)
    }

    /// The model and the live-region announcements as they are now.
    fn outcome(mounted: &Mounted<M>) -> Outcome<M> {
        Outcome {
            model: (mounted.model)(),
            announcements: tree(mounted).map_or_default(|tree| {
                tree.nodes()
                    .filter(|node| node.live().is_some())
                    .filter_map(|node| node.label().map(str::to_owned))
                    .collect()
            }),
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
            let mut mounted = self.mount();
            mounted
                .laid
                .set_system_preferences(SystemPreferences::default().with_motion(motion));
            mounted.laid.pump();
            if Self::invoke_custom_action(&mut mounted, label).is_none() {
                self.failures.push(format!(
                    "  - {label:?} by {path}: the path could not be driven"
                ));
                continue;
            }
            for _ in 0..REDUCED_FRAMES {
                mounted.laid.pump_for(Duration::from_millis(16));
            }
            let outcome = Self::outcome(&mounted);
            self.compare(label, reference, (&path, outcome), initial);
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

    fn invoke_custom_action(mounted: &mut Mounted<M>, label: &str) -> Option<()> {
        let (target, id) = {
            let tree = tree(mounted)?;
            tree.nodes().find_map(|node| {
                node.raw()
                    .custom_actions()
                    .iter()
                    .find(|action| action.description == label)
                    .map(|action| (node.id(), action.id))
            })?
        };
        mounted
            .laid
            .invoke_semantics_action(request(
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
    fn focus_row(mounted: &mut Mounted<M>, label: &str) -> Option<()> {
        for _ in 0..MAX_TABS {
            press(mounted, &SingleActivator::named(NamedKey::Tab));
            mounted.laid.pump();
            if Self::focus_offers(mounted, label)? {
                return Some(());
            }
        }
        let target = tree(mounted)?
            .nodes()
            .find(|node| offers(node, label))?
            .id();
        for _ in 0..MAX_TABS {
            press(mounted, &SingleActivator::named(NamedKey::Tab));
            mounted.laid.pump();
            if Self::walk_to(mounted, target) {
                return Some(());
            }
        }
        None
    }

    /// Walk focus from where it is to `target` with the arrow keys: along a
    /// row of a grid to its end, down a row, back along that row, and so on,
    /// which in a list (whose cross-axis arrows move nothing) walks it down.
    fn walk_to(mounted: &mut Mounted<M>, target: crate::a11y::NodeId) -> bool {
        let mut along = NamedKey::ArrowRight;
        for _ in 0..MAX_TABS {
            for _ in 0..MAX_TABS {
                let at = Self::focused(mounted);
                if at == Some(target) {
                    return true;
                }
                press(mounted, &SingleActivator::named(along));
                mounted.laid.pump();
                if Self::focused(mounted) == at {
                    break;
                }
            }
            let at = Self::focused(mounted);
            press(mounted, &SingleActivator::named(NamedKey::ArrowDown));
            mounted.laid.pump();
            if Self::focused(mounted) == at {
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
    fn focus_offers(mounted: &Mounted<M>, label: &str) -> Option<bool> {
        Some(
            tree(mounted)?
                .focus()
                .is_some_and(|node| offers(&node, label)),
        )
    }

    /// The focused node.
    fn focused(mounted: &Mounted<M>) -> Option<crate::a11y::NodeId> {
        tree(mounted)?.focus().map(|node| node.id())
    }

    fn control_paths(&mut self, label: &str, reference: &(&str, Outcome<M>), initial: &M) {
        let min_target = minimum_target().get();
        for device in [Device::Mouse, Device::Touch, Device::Virtual] {
            let path = format!("its control, pressed with {device:?}");
            if let Some(outcome) = self.path(label, &path, |_, mounted| {
                let center = control_center(mounted, label)?;
                mounted.laid.replay(&device.tap(center));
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
        let outcome = self.path(label, path, |_, mounted| {
            let bounds = control_bounds(mounted, label)?;
            let row = row_center(mounted, label)?;
            let center = center_of(bounds);
            let reach = min_target / 2.0 - 1.0;
            let beside = if bounds.y1 - bounds.y0 < min_target {
                Offset::new(center.dx, center.dy + reach)
            } else if bounds.x1 - bounds.x0 < min_target {
                let away = if center.dx >= row.dx { reach } else { -reach };
                Offset::new(center.dx + away, center.dy)
            } else {
                drawn_large_enough = true;
                return Some(());
            };
            mounted.laid.replay(&Device::Touch.tap(beside));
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
        let probe = self.mount();
        let bounds = companion_node(&probe, command)
            .and_then(|node| node_bounds(&probe, node).ok_or(CompanionFailure::Unplaced));
        drop(probe);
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
        for device in [Device::Mouse, Device::Touch, Device::Virtual] {
            let path = format!("its companion's node, pressed with {device:?}");
            if let Some(outcome) = self.path(label, &path, |_, mounted| {
                let node = companion_node(mounted, command).ok()?;
                let center = center_of(node_bounds(mounted, node)?);
                mounted.laid.replay(&device.tap(center));
                Some(())
            }) {
                self.compare(label, reference, (&path, outcome), initial);
            }
        }
        let path = "its companion's node, clicked by assistive technology";
        if let Some(outcome) = self.path(label, path, |_, mounted| {
            let node = companion_node(mounted, command).ok()?;
            mounted
                .laid
                .invoke_semantics_action(request(Action::Click, node, None))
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
                Opener::SecondaryClick(Device::Mouse),
            ),
            (
                "a virtual pointer's secondary press".to_owned(),
                Opener::SecondaryClick(Device::Virtual),
            ),
            ("a long press".to_owned(), Opener::LongPress),
            ("ShowContextMenu".to_owned(), Opener::Assistive),
            (
                "the control focus reveals".to_owned(),
                Opener::RevealedControl(None),
            ),
        ];
        for device in [Device::Mouse, Device::Touch, Device::Virtual] {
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
            if let Some(outcome) = self.path(label, &path, |run, mounted| {
                run.open_menu(mounted, label, opener)?;
                let target = open_submenus(mounted, label)?;
                mounted
                    .laid
                    .invoke_semantics_action(request(Action::Click, target, None))
                    .ok()?;
                Some(())
            }) {
                self.compare(label, reference, (&path, outcome), initial);
            }
        }
        for device in [Device::Mouse, Device::Virtual] {
            let path =
                format!("its menu, opened by a secondary press, item pressed with {device:?}");
            if let Some(outcome) = self.path(label, &path, |run, mounted| {
                run.open_menu(mounted, label, &Opener::SecondaryClick(device))?;
                let target = open_submenus(mounted, label)?;
                let center = {
                    let tree = tree(mounted)?;
                    let node = tree.nodes().find(|node| node.id() == target)?;
                    center_of(tree.window_bounds(&node)?)
                };
                mounted.laid.replay(&device.tap(center));
                Some(())
            }) {
                self.compare(label, reference, (&path, outcome), initial);
            }
        }
    }

    fn open_menu(&mut self, mounted: &mut Mounted<M>, label: &str, opener: &Opener) -> Option<()> {
        match opener {
            Opener::SecondaryClick(device) => {
                let center = row_center(mounted, label)?;
                mounted.laid.replay(&device.secondary_press(center)?);
            }
            Opener::LongPress => {
                let center = row_center(mounted, label)?;
                let press = TouchScript::new("long press")
                    .down(1, center)
                    .wait(HOLD)
                    .up(1)
                    .build()
                    .expect("BUG: the long press lifts its finger");
                mounted.laid.replay(&press);
            }
            Opener::Assistive => {
                // The row offering the command: in a list, every row has a
                // menu, and only some offer a given move.
                let target = {
                    let tree = tree(mounted)?;
                    let opens = |node: &A11yNode<'_>| node.supports_action(Action::ShowContextMenu);
                    tree.nodes()
                        .find(|node| opens(node) && offers(node, label))
                        .or_else(|| tree.nodes().find(opens))?
                        .id()
                };
                mounted
                    .laid
                    .invoke_semantics_action(request(Action::ShowContextMenu, target, None))
                    .ok()?;
            }
            Opener::Key(key) => {
                Self::focus_row(mounted, label)?;
                press(mounted, key);
            }
            Opener::RevealedControl(device) => {
                let before: Vec<String> = buttons(mounted);
                Self::focus_row(mounted, label)?;
                let (revealed, bounds) = {
                    let tree = tree(mounted)?;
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
                    Some(device) => mounted.laid.replay(&device.tap(center_of(bounds))),
                    None => {
                        mounted
                            .laid
                            .invoke_semantics_action(request(Action::Click, revealed, None))
                            .ok()?;
                    }
                }
            }
        }
        mounted.laid.pump_for(Duration::from_millis(16));
        mounted.laid.pump();
        Some(())
    }

    fn escape_changes_nothing(&mut self, label: Option<&str>, initial: &M) {
        let Some(label) = label else {
            return;
        };
        if let Some(outcome) = self.path(label, "Escape", |_, mounted| {
            Self::focus_row(mounted, label)?;
            press(mounted, &SingleActivator::named(NamedKey::Escape));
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
    SecondaryClick(Device),
    LongPress,
    Assistive,
    Key(SingleActivator),
    /// The control keyboard focus in the row reveals, clicked by assistive
    /// technology, or pressed with a pointer.
    RevealedControl(Option<Device>),
}

/// The pointer a single-pointer path uses.
#[derive(Debug, Clone, Copy)]
enum Device {
    Mouse,
    Touch,
    /// A dwell or switch device reporting its own kind (ADR-0216 §3).
    Virtual,
}

impl Device {
    fn tap(self, at: Offset<f64>) -> PointerScript {
        let wait = Duration::from_millis(16);
        match self {
            Self::Mouse => MouseScript::new("mouse press")
                .press(at)
                .wait(wait)
                .release()
                .build(),
            Self::Touch => TouchScript::new("touch press")
                .down(1, at)
                .wait(wait)
                .up(1)
                .build(),
            Self::Virtual => VirtualScript::new("virtual press", virtual_device())
                .press(at)
                .wait(wait)
                .release()
                .build(),
        }
        .expect("BUG: a press releases its contact")
    }

    /// A press of the secondary button at `at`; `None` for a finger, which
    /// has no buttons.
    fn secondary_press(self, at: Offset<f64>) -> Option<PointerScript> {
        let wait = Duration::from_millis(16);
        let script = match self {
            Self::Mouse => MouseScript::new("secondary click")
                .press_button(at, PointerButton::SECONDARY)
                .wait(wait)
                .release()
                .build(),
            Self::Virtual => VirtualScript::new("virtual secondary press", virtual_device())
                .press_button(at, PointerButton::SECONDARY)
                .wait(wait)
                .release()
                .build(),
            Self::Touch => return None,
        };
        Some(script.expect("BUG: a press releases its button"))
    }
}

/// The device of the virtual pointer the paths press with.
fn virtual_device() -> DeviceId {
    DeviceId::try_from(7_u64).expect("BUG: a nonzero device id")
}

fn tree<M>(mounted: &Mounted<M>) -> Option<A11yTree> {
    mounted.laid.a11y_tree()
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

/// The published node the companion registered on `mounted`'s link names for
/// `command`.
fn companion_node<M>(
    mounted: &Mounted<M>,
    command: &GestureCommand,
) -> Result<crate::a11y::NodeId, CompanionFailure> {
    let Alternative::Companion(spec) = mounted.alternatives.alternative() else {
        unreachable!("BUG: only a companion's alternatives are asked for a companion's node");
    };
    let anchor = spec.node_for(command)?;
    let named = mounted.laid.a11y_nodes_named_by(&anchor);
    let published = tree(mounted);
    let [node] = named.as_slice() else {
        return Err(if named.is_empty() {
            CompanionFailure::Unpublished
        } else {
            CompanionFailure::Ambiguous(named.len())
        });
    };
    if published.is_some_and(|tree| tree.nodes().any(|candidate| candidate.id() == *node)) {
        Ok(*node)
    } else {
        Err(CompanionFailure::Unpublished)
    }
}

fn node_bounds<M>(
    mounted: &Mounted<M>,
    node: crate::a11y::NodeId,
) -> Option<crate::a11y::A11yRect> {
    let tree = tree(mounted)?;
    let node = tree.nodes().find(|candidate| candidate.id() == node)?;
    tree.window_bounds(&node)
}

/// The minimum target a control and its companions are held to: the default
/// gesture settings' extent, the neutral platform's touch preset. Every path
/// presses with a finger as well as a mouse and a virtual pointer, so the check
/// holds each target to what a finger needs. `audit.accessibility` judges another
/// minimum, its window's for the platform's primary pointer (a mouse on a
/// desktop platform, whose presets ask less than a finger's); both compare
/// through [`MinimumTarget::admits`].
fn minimum_target() -> MinimumTarget {
    MinimumTarget::try_new(GestureSettings::default().min_target())
        .expect("BUG: the default gesture settings' minimum target is finite and positive")
}

fn request(action: Action, target: crate::a11y::NodeId, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: target,
        data,
    }
}

/// Press and release `activator`'s key with its modifiers; on-release
/// activators match the release.
fn press<M>(mounted: &Mounted<M>, activator: &SingleActivator) {
    let manager = mounted.laid.focus_manager();
    for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
        let event = KeyEvent::new(
            state,
            activator.trigger().clone(),
            Code::Unidentified,
            EventTime::from_nanos(0),
        )
        .with_modifiers(activator.modifiers());
        let _ = manager.dispatch_key_event(&event);
    }
}

fn is_menu_item(role: Role) -> bool {
    matches!(role, Role::MenuItem | Role::MenuItemCheckBox | Role::Button)
}

fn buttons<M>(mounted: &Mounted<M>) -> Vec<String> {
    tree(mounted).map_or_default(|tree| {
        tree.nodes()
            .filter(|node| node.role() == Role::Button)
            .filter_map(|node| node.label().map(str::to_owned))
            .collect()
    })
}

/// Open the submenus on the way to the command named `name` from the open menu,
/// as assistive technology does, and answer its line: "Export, CSV" is "CSV" in
/// the submenu "Export". Each part of the name is looked for in the menu the
/// one before it opened, since the menus over it may have a line of that name.
fn open_submenus<M>(mounted: &mut Mounted<M>, name: &str) -> Option<NodeId> {
    let mut label = name;
    let mut behind: Vec<NodeId> = Vec::new();
    loop {
        let submenu = {
            let tree = tree(mounted)?;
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
        (mounted.laid)
            .invoke_semantics_action(request(Action::Click, submenu, None))
            .ok()?;
        mounted.laid.pump_for(Duration::from_millis(16));
        mounted.laid.pump();
    }
}

fn center_of(rect: crate::a11y::A11yRect) -> Offset<f64> {
    Offset::new(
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
fn row_center<M>(mounted: &Mounted<M>, label: &str) -> Option<Offset<f64>> {
    let tree = tree(mounted)?;
    let row = tree.nodes().find(|node| offers(node, label))?;
    Some(center_of(tree.window_bounds(&row)?))
}

fn control_bounds<M>(mounted: &Mounted<M>, label: &str) -> Option<crate::a11y::A11yRect> {
    let tree = tree(mounted)?;
    let node = tree.find_by_role_and_label(Role::Button, label).ok()?;
    tree.window_bounds(&node)
}

fn control_center<M>(mounted: &Mounted<M>, label: &str) -> Option<Offset<f64>> {
    control_bounds(mounted, label).map(center_of)
}

//! Input dispatch and focus coordination.

use super::UiRuntime;
use super::presentation_lifecycle::HostLifecycle;
use crate::epoch::FrameCommitState;
use crate::held_input::begins_scroll;
use crate::presentation::{PresentationLifecycle, PresentationState};
use crate::renderer_binding::{EnclosingMarks, ViewHitTest};
use flui_foundation::panic::{CaughtPanic, FirstPanic, catch};
use flui_foundation::{InputSequenceId, PresentationId, PressId};
use flui_interaction::{events::PointerEvent, ids::InputSurface, pointer::DownHit};
use flui_platform::input::keyboard::KeyState;
use flui_platform::input::pointer::{ButtonChange, PointerButton};
use flui_platform::transfer::drag::OsDragRequest;
use flui_platform::{DragDropEvent, EventTime, FrameRequest, PlatformInput};
use flui_scheduler::AppLifecycleState;
use std::cell::Cell;

/// Runtime-level arbitration of which presentation currently owns OS keyboard
/// focus. One [`FocusManager`](flui_interaction::focus::FocusManager) exists per presentation
/// (`PresentationState::focus_manager`), but only ONE presentation's tree
/// should ever receive a keyboard event at a time — the one whose native
/// window the platform most recently reported as focused.
/// [`UiRuntime::handle_input_addressed`]'s `Keyboard` arm routes there,
/// deliberately never to whichever presentation an individual event happens
/// to be stamped for: a stray or racing keyboard event addressed to a
/// presentation that is not (or no longer) the OS-focused one must still
/// land on the active one, matching a real OS's single-keyboard-focus model
/// rather than trusting the per-event address.
///
/// Defaults to the UI runtime's initial presentation. A UI runtime may host N resident
/// presentations, so focus starts on the primary and moves only once a
/// genuine `WindowFocus(true)` event names a different live forest member;
/// secondary widget content and frame submission remain unwired.
pub(super) struct FocusCoordinator {
    active: Cell<PresentationId>,
}

impl FocusCoordinator {
    pub(super) fn new(initial: PresentationId) -> Self {
        Self {
            active: Cell::new(initial),
        }
    }

    /// The presentation keyboard input currently routes to.
    pub(super) fn active(&self) -> PresentationId {
        self.active.get()
    }

    /// Record that `id` is now the active presentation. Two write sides:
    /// `PlatformToUi::WindowFocus(true)` handling (`flui-app`'s `runner/owner_dispatch.rs`) calls this
    /// with the event's own addressed presentation when its native window
    /// gains OS focus; [`UiRuntime::close_presentation_entered`] calls this
    /// with the surviving primary when `id` is the presentation being
    /// closed and it was the active one (never leave this pointing at a
    /// presentation the forest is about to drop).
    ///
    /// A `WindowFocus(false)` (focus LOST) never calls this: losing focus
    /// names no new owner, so the coordinator keeps pointing at whichever
    /// presentation held it most recently (losing OS focus does not un-focus
    /// the last-focused element; a *different* window gaining focus does).
    pub(super) fn note_focus_gained(&self, id: PresentationId) {
        self.active.set(id);
    }
}

/// What applying one platform input did: whether a handler consumed it (a
/// key a shortcut or focused node handled), the input sequence its
/// dispatch placed it in, and whether it was held for its presentation's
/// committed tree instead, its row then recorded where it is dispatched.
#[derive(Debug, Clone, Copy, Default)]
struct InputResult {
    handled: bool,
    sequence: Option<InputSequenceId>,
    held: bool,
}

/// Where one platform input is dispatched, and so where its row says it
/// went: the presentation whose tree receives it and the surface of that
/// presentation's window it is applied to.
#[derive(Debug, Clone, Copy)]
struct InputTarget {
    presentation: PresentationId,
    surface: InputSurface,
}

/// Who sent an input: the platform, or the development agent injecting it (ADR-0288 §9). The
/// two take one path; an agent's journal marks the agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputOrigin {
    /// The platform: the user's input, or a host replaying it.
    Platform,
    /// The development agent's `input.inject` or `input.release_actions`.
    Agent,
}

/// Whether the UI runtime's input entry point must drop `input` outright,
/// before ever reaching the per-kind dispatch above, given the
/// presentation's current lifecycle. The match arms below are the
/// per-lifecycle rationale: a suspended presentation drops pointer/drag input (no gesture
/// arena to resolve into) but still accepts keyboard/IME (a background
/// window can keep text-input focus), while a not-yet-attached or closing
/// presentation drops everything.
///
/// Explicit and exhaustive over **both** axes — lifecycle and input kind —
/// with no wildcard on the input axis: adding a `PlatformInput` variant
/// breaks this match at compile time instead of silently falling through a
/// `_` arm.
pub(super) fn input_dropped_by_lifecycle(
    lifecycle: PresentationLifecycle,
    input: &PlatformInput,
) -> bool {
    match lifecycle {
        PresentationLifecycle::Created
        | PresentationLifecycle::Closing
        | PresentationLifecycle::Closed => true,
        PresentationLifecycle::Suspended => match input {
            PlatformInput::Pointer(_)
            | PlatformInput::PointerFrame(_)
            | PlatformInput::DragDrop(_) => true,
            // Keyboard/IME keep flowing; capabilities describe the session,
            // not an interaction, so a suspended window keeps them current.
            PlatformInput::Keyboard(_) | PlatformInput::Ime(_) | PlatformInput::Capabilities(_) => {
                false
            }
        },
        PresentationLifecycle::SurfaceAttached => false,
    }
}

/// Marks `presentation`'s press as committing its composition for as long as
/// it lives, restoring the enclosing mark on every exit, unwinding included.
struct PressCommit<'a> {
    cell: &'a Cell<Option<PresentationId>>,
    previous: Option<PresentationId>,
}

impl<'a> PressCommit<'a> {
    fn begin(cell: &'a Cell<Option<PresentationId>>, presentation: PresentationId) -> Self {
        Self {
            cell,
            previous: cell.replace(Some(presentation)),
        }
    }
}

impl Drop for PressCommit<'_> {
    fn drop(&mut self) {
        self.cell.set(self.previous);
    }
}

/// Whether `input` begins a pointer contact: a press, alone or in a frame.
/// A press resolves the presentation's composition before it is dispatched
/// (ADR-0142 item 4).
pub(crate) fn begins_contact(input: &PlatformInput) -> bool {
    let is_press = |event: &PointerEvent| matches!(event, PointerEvent::Down(_));
    match input {
        PlatformInput::Pointer(event) => is_press(event),
        PlatformInput::PointerFrame(frame) => frame.events().iter().any(is_press),
        PlatformInput::Keyboard(_)
        | PlatformInput::Ime(_)
        | PlatformInput::DragDrop(_)
        | PlatformInput::Capabilities(_) => false,
    }
}

/// A safe, content-free discriminator for a [`PlatformInput`] — never the
/// payload itself. Logging text-input/IME payloads and drag-and-drop payloads
/// is forbidden; this is the only thing about an input event that may reach a
/// trace/log line.
pub(super) fn input_kind(input: &PlatformInput) -> &'static str {
    match input {
        PlatformInput::Pointer(_) => "pointer",
        PlatformInput::PointerFrame(_) => "pointer_frame",
        PlatformInput::Keyboard(_) => "keyboard",
        PlatformInput::Ime(_) => "ime",
        PlatformInput::DragDrop(_) => "drag_drop",
        PlatformInput::Capabilities(_) => "capabilities",
    }
}

/// A safe, content-free discriminator for a [`DragDropEvent`] — never the
/// carried offer/payload.
pub(super) fn drag_drop_kind(event: &DragDropEvent) -> &'static str {
    match event {
        DragDropEvent::Entered { .. } => "entered",
        DragDropEvent::Moved { .. } => "moved",
        DragDropEvent::Dropped { .. } => "dropped",
        DragDropEvent::Exited { .. } => "exited",
    }
}

/// Whether `event` is the press of Escape that cancels a drag: its first
/// press, while no input method composes.
fn is_escape_press(event: &flui_platform::input::keyboard::KeyEvent) -> bool {
    use flui_platform::input::keyboard::{ImeComposition, Key, KeyPress, NamedKey};
    matches!(
        event.state,
        KeyState::Down(KeyPress::First | KeyPress::Unpaired)
    ) && event.composition == ImeComposition::Inactive
        && event.key == Key::Named(NamedKey::Escape)
}

/// Whether `event` is a key going down that says something of its own: a modifier is said with the
/// key it modifies.
fn says_a_key(event: &flui_platform::input::keyboard::KeyEvent) -> bool {
    matches!(event.state, KeyState::Down(_))
        && !flui_interaction::__runtime::is_modifier(&event.key)
}

/// Whether `event` is an unmodified Back key press (`GoBack` or `BrowserBack`),
/// which falls back to the presentation's active route stacks when keyboard
/// focus sits above every route scope.
fn is_unmodified_back_press(event: &flui_platform::input::keyboard::KeyEvent) -> bool {
    use flui_platform::input::keyboard::{ImeComposition, Key, KeyPress, Modifiers, NamedKey};
    let modified = [
        Modifiers::SHIFT,
        Modifiers::CONTROL,
        Modifiers::ALT,
        Modifiers::META,
    ]
    .into_iter()
    .any(|modifier| event.modifiers.contains(modifier));
    matches!(
        event.state,
        KeyState::Down(KeyPress::First | KeyPress::Unpaired)
    ) && event.composition == ImeComposition::Inactive
        && !modified
        && matches!(
            event.key,
            Key::Named(NamedKey::GoBack | NamedKey::BrowserBack)
        )
}

/// Whether `event` pressed a pointer button: a contact beginning, or another
/// button going down during one.
fn pointer_pressed(event: &PointerEvent) -> bool {
    matches!(
        event,
        PointerEvent::Down(_) | PointerEvent::ButtonChange(ButtonChange::Pressed(_))
    )
}

/// Whether `event` presses, lets go or loses a press, scrolls or zooms, which a held modifier
/// may go with.
fn goes_with_a_key(event: &PointerEvent) -> bool {
    matches!(
        event,
        PointerEvent::Down(_)
            | PointerEvent::ButtonChange(_)
            | PointerEvent::Up(_)
            | PointerEvent::Cancel(_)
            | PointerEvent::Scroll(_)
            | PointerEvent::PanZoom(_)
            | PointerEvent::TouchpadSwipe(_)
            | PointerEvent::SmartZoom(_)
    )
}

/// Whether `input` is a discrete act of the user: a key going down (not its
/// repeat) or a pointer button pressed. Only these try a dropped frame before
/// its backoff ends.
fn is_discrete_press(input: &PlatformInput) -> bool {
    use flui_platform::input::keyboard::KeyPress;
    match input {
        PlatformInput::Keyboard(event) => {
            matches!(
                event.state,
                KeyState::Down(KeyPress::First | KeyPress::Unpaired)
            )
        }
        PlatformInput::Pointer(event) => pointer_pressed(event),
        PlatformInput::PointerFrame(frame) => frame.events().iter().any(pointer_pressed),
        PlatformInput::Ime(_) | PlatformInput::DragDrop(_) | PlatformInput::Capabilities(_) => {
            false
        }
    }
}

/// Whether `input` is an act of the user that asks for a given-up device again
/// (ADR-0602 §1): a press, a key, or text from an input method, which sends no
/// key on a phone.
fn is_act(input: &PlatformInput) -> bool {
    match input {
        PlatformInput::Ime(event) => matches!(
            event,
            flui_platform::ImeEvent::Preedit { .. } | flui_platform::ImeEvent::Commit(_)
        ),
        _ => is_discrete_press(input),
    }
}

/// The back button (X1) going down or up in `event`, and when.
fn back_button_change(event: &PointerEvent) -> Option<(KeyState, EventTime)> {
    let (state, button, time) = match event {
        PointerEvent::Down(press) | PointerEvent::ButtonChange(ButtonChange::Pressed(press)) => (
            KeyState::Down(flui_platform::input::keyboard::KeyPress::First),
            press.button(),
            press.sample.time,
        ),
        PointerEvent::Up(release) | PointerEvent::ButtonChange(ButtonChange::Released(release)) => {
            (KeyState::Up, release.button(), release.sample.time)
        }
        _ => return None,
    };
    (button == PointerButton::BACK).then_some((state, time))
}

impl UiRuntime {
    /// Finish an addressed input dispatch without letting a secondary platform
    /// wake panic replace the dispatch failure that caused the redraw request.
    ///
    /// The redraw flags are set before the wake runs, so even a panicking wake
    /// leaves durable demand behind. When both phases panic, the dispatch
    /// payload remains the first failure and the wake payload is discarded by
    /// [`FirstPanic`].
    pub(super) fn finish_addressed_input_dispatch(
        &self,
        presentation: &PresentationState,
        mut dispatch: FirstPanic,
    ) {
        // An input can pop or push a route (a key bound to `BackIntent`, a
        // tapped back button): the platform hears the stack before the next
        // system Back can reach it, frames on or off.
        dispatch.contain(|| presentation.sync_system_navigation());
        // The redraw wake runs contained so the dispatch failure is kept.
        dispatch.contain(|| {
            self.request_redraw_for(presentation);
        });
        dispatch.resume();
    }

    // ========================================================================
    // Input dispatch
    // ========================================================================

    /// Handle a platform input event while this UI runtime is already entered,
    /// addressed to exactly one presentation this UI runtime hosts.
    ///
    /// `presentation_id` is the exact presentation `dispatch_platform_ui_runtime`
    /// (`flui-app`'s `runner/owner_dispatch.rs`) stamped this event with at enqueue time — the window
    /// that produced it, resolved through `WindowRegistry` at enqueue — never
    /// assumed to be this UI runtime's primary. A `presentation_id` this UI runtime no
    /// longer hosts (closed between enqueue and drain) is a traced drop,
    /// never a panic or a silent fall-through to the forest's primary.
    ///
    /// Pointer/IME/drag-drop events go to the ADDRESSED presentation's own
    /// gesture/text-input state — never a sibling's, and never falling
    /// through to the primary when the addressed id is missing (pointer:
    /// `input_stamped_for_b_never_reaches_as_arena`). Keyboard is the one
    /// exception: it always goes to the focus coordinator's currently
    /// ACTIVE presentation instead of the stamped one — see
    /// `FocusCoordinator`'s own doc for why
    /// (`panicking_keyboard_dispatch_keeps_priority_over_a_panicking_wake`
    /// stamps a key for the primary and observes the active sibling's
    /// handler run).
    ///
    /// `input_dropped_by_lifecycle` gates every kind next, against the
    /// RESOLVED target's own lifecycle (not necessarily `presentation_id`'s,
    /// for `Keyboard`): `Closing`/`Closed` refuses all input; `Suspended`
    /// drops pointer/drag-drop only (keyboard/IME keep flowing, so a flaky
    /// or absent occlusion signal never becomes a keystroke blackout).
    ///
    /// Pointer events are coalesced by the target presentation's own
    /// `GestureBinding` — high-frequency move events are stored and flushed
    /// by the draw step of [`Self::pump`]. Keyboard and IME first deliver that
    /// target's pending motion without waiting for a frame or ending contacts.
    /// A motion callback failure does not erase the following input; both are
    /// contained independently and the first failure remains authoritative.
    ///
    /// Returns whether a handler consumed the event: a key event a global
    /// key handler (a shortcut) or a focused node handled. Every other kind,
    /// and any event dropped above, returns `false`, so the host may keep
    /// its own default for it (Alt+F4, the system menu).
    ///
    /// While a tap records, the input is recorded after its dispatch
    /// committed, with the sequence the dispatch placed it in and followed by
    /// the arena verdicts it produced (ADR-0215 §1); a dispatch failure is
    /// recorded too and then resumed. Its row names the window and surface it
    /// was dispatched to, not the ones it was stamped for: a key on the active
    /// presentation's window. Pointer input held for the tree's commit is
    /// recorded where it is dispatched or discarded instead.
    pub fn handle_input_addressed(
        &self,
        presentation_id: PresentationId,
        input: PlatformInput,
    ) -> bool {
        self.handle_input_on(presentation_id, InputSurface::Window, input)
    }

    /// [`handle_input_addressed`](Self::handle_input_addressed) for input a
    /// surface of `presentation_id`'s window reported: the window itself, a popup of it whose page
    /// the committed tree holds ([`InputSurface::Popup`], ADR-0536 §6), or
    /// a surface [`embed_surface`](Self::embed_surface) embedded in it, whose
    /// positions are local to the subtree it shows and which hit-tests only
    /// that subtree. Pointer input on a popup or an embedded surface keeps that surface's own
    /// contacts, hover, coalescing and latches (ADR-0207 §5) and is held,
    /// like the window's, until the tree it hit-tests is committed. Pointer
    /// input on a surface that shows no subtree (a popup without a page, released, or minted without a
    /// root) is refused and logged at debug level. Keyboard,
    /// IME, drag-and-drop and capability input belong to the window whatever
    /// surface reported them, and are recorded on it. A drag reported on a popup is
    /// refused: its point counts from the popup's page, where the window's
    /// receivers are not, and a drop there ends failed.
    pub fn handle_input_on(
        &self,
        presentation_id: PresentationId,
        surface: InputSurface,
        input: PlatformInput,
    ) -> bool {
        self.handle_input_from(presentation_id, surface, input, InputOrigin::Platform)
    }

    /// Whether something in `presentation_id`'s window takes a pointer where `event` is, as the
    /// window was laid out last: `false` over what lets the pointer through to whatever the host
    /// shows under the window, before the first frame, and for an event with no place. A scroll goes on
    /// being taken where the pointer left what scrolls. It
    /// delivers nothing, and reads each motion track where the event's own hit test will.
    #[must_use]
    pub fn takes_pointer_event(
        &self,
        presentation_id: PresentationId,
        event: &PointerEvent,
    ) -> bool {
        let Some(presentation) = self.presentations.get(presentation_id) else {
            return false;
        };
        // What will not be dispatched is not taken.
        if self.refuses_input(presentation)
            || presentation.lifecycle() != PresentationLifecycle::SurfaceAttached
        {
            return false;
        }
        if let PointerEvent::Scroll(scroll) = event {
            let claimed = || {
                let gestures = presentation.gestures();
                gestures.is_scroll_claimed(InputSurface::Window, scroll)
            };
            // One held for the frame that is not drawn yet will claim what follows it.
            let waiting = || {
                let goes_on = !begins_scroll(scroll);
                let held = goes_on.then(|| {
                    let queue = presentation.held_pointer_input().borrow();
                    queue.waiting_scrolls(scroll.pointer.into())
                });
                (held.into_iter().flatten())
                    .any(|held| Self::could_claim_scroll(presentation, &held))
            };
            if claimed() || waiting() {
                return true;
            }
        }
        Self::is_taken_at(presentation, event)
    }

    /// Whether something of `presentation` could take the sequence of `event`, a scroll not dispatched
    /// yet, where it is. A tree that panics or cannot answer now takes nothing: the event's own hit
    /// test tells of it.
    fn could_claim_scroll(presentation: &PresentationState, event: &PointerEvent) -> bool {
        use flui_interaction::events::PointerEventExt as _;
        let (PointerEvent::Scroll(scroll), Some(position)) = (event, event.position()) else {
            return false;
        };
        let query = presentation.pointer_hit_query(scroll.pointer.kind, event.time());
        let mut path = presentation.gestures().hit_paths().path();
        let hit = presentation.renderer().hit_test(&mut path, position, query);
        if let ViewHitTest::Answered {
            panic: Some(caught),
        } = hit
        {
            flui_foundation::panic::discard_payload(caught.into_payload());
            return false;
        }
        flui_interaction::binding::GestureBinding::could_claim_scroll(scroll, &path)
    }

    /// Whether something in `presentation`'s tree takes a pointer at the place and time of `event`.
    fn is_taken_at(presentation: &PresentationState, event: &PointerEvent) -> bool {
        use flui_interaction::events::PointerEventExt as _;
        let Some(position) = event.position() else {
            return false;
        };
        let kind = event
            .pointer_kind()
            .unwrap_or(flui_interaction::events::PointerKind::Unknown);
        let query = presentation.pointer_hit_query(kind, event.time());
        presentation
            .renderer()
            .takes_pointer_at(position, query)
            .unwrap_or(false)
    }

    /// [`handle_input_on`](Self::handle_input_on) for input from `origin`.
    pub(super) fn handle_input_from(
        &self,
        presentation_id: PresentationId,
        surface: InputSurface,
        input: PlatformInput,
        origin: InputOrigin,
    ) -> bool {
        if matches!(
            (surface, &input),
            (InputSurface::Popup(_), PlatformInput::DragDrop(_))
        ) {
            tracing::warn!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation_id.as_u64(),
                "refusing a drag reported on a popup: its point is not one of the window"
            );
            self.refuse_drag(presentation_id, &input);
            return false;
        }
        let recording = self.begin_recorded_input();
        // Resolved once, before dispatch: the row names where the input went
        // even when a handler it reaches moves keyboard focus.
        let target = self.input_target(presentation_id, surface, &input);
        if !recording {
            return self
                .apply_platform_input(presentation_id, target, input, false, origin)
                .handled;
        }
        let keyboard = matches!(input, PlatformInput::Keyboard(_));
        let recorded = input.clone();
        let input_result =
            catch(|| self.apply_platform_input(presentation_id, target, input, true, origin));
        let (outcome, sequence) = match &input_result {
            // Its row waits for the dispatch; the rows of input the hold
            // discarded go out now.
            Ok(input_result) if input_result.held => {
                self.deliver_input_records();
                return input_result.handled;
            }
            Ok(input_result) if keyboard && !input_result.handled => {
                (crate::owner::InputOutcome::Unhandled, input_result.sequence)
            }
            Ok(input_result) => (crate::owner::InputOutcome::Handled, input_result.sequence),
            Err(_) => (crate::owner::InputOutcome::Handled, None),
        };
        self.record_dispatched(
            target.presentation,
            target.surface,
            crate::HostInput::Platform(recorded),
            outcome,
            sequence,
        );
        input_result.map_or_else(|caught| caught.raise(), |input_result| input_result.handled)
    }

    /// Where `input`, stamped for `presentation_id` and reported by `surface`
    /// of its window, is dispatched. Keyboard goes to the active
    /// presentation whatever presentation it was stamped for
    /// ([`FocusCoordinator`]); every other kind to the stamped one. Pointer
    /// input stays on the surface that reported it; keyboard, IME,
    /// drag-and-drop and capability input belong to the window.
    fn input_target(
        &self,
        presentation_id: PresentationId,
        surface: InputSurface,
        input: &PlatformInput,
    ) -> InputTarget {
        match input {
            PlatformInput::Pointer(_) | PlatformInput::PointerFrame(_) => InputTarget {
                presentation: presentation_id,
                surface,
            },
            PlatformInput::Keyboard(_) => InputTarget {
                presentation: self.focus_coordinator.active(),
                surface: InputSurface::Window,
            },
            PlatformInput::Ime(_) | PlatformInput::DragDrop(_) | PlatformInput::Capabilities(_) => {
                InputTarget {
                    presentation: presentation_id,
                    surface: InputSurface::Window,
                }
            }
        }
    }

    /// Apply `input`, stamped for `presentation_id`, at `target`; while
    /// `recording`, pointer input held for the tree's commit takes its input
    /// row along. Input from `origin` is journaled for an agent as it is
    /// routed.
    fn apply_platform_input(
        &self,
        presentation_id: PresentationId,
        target: InputTarget,
        input: PlatformInput,
        recording: bool,
        origin: InputOrigin,
    ) -> InputResult {
        let target_id = target.presentation;
        let Some(presentation) = self.presentations.get(target_id) else {
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = target_id.as_u64(),
                stamped_presentation_id = presentation_id.as_u64(),
                input_kind = input_kind(&input),
                "dropping input addressed to a presentation this ui_runtime no longer hosts"
            );
            self.refuse_drag(target_id, &input);
            return InputResult::default();
        };
        if self.input_dropped_for(presentation, target.surface, &input) {
            self.refuse_drag(target_id, &input);
            return InputResult::default();
        }
        let pointer = matches!(
            input,
            PlatformInput::Pointer(_) | PlatformInput::PointerFrame(_)
        );
        if pointer && self.press_commit.get() == Some(target_id) {
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = target_id.as_u64(),
                input_kind = input_kind(&input),
                "dropping pointer input sent from the composition commit of a press"
            );
            return InputResult::default();
        }
        // Before the input goes anywhere: one dropped below is an act all the same. A wake that
        // panics holds back neither the input nor its dispatch.
        let mut asked = FirstPanic::new();
        if is_act(&input) && presentation.frozen_picture().note_act() {
            asked.contain(|| self.wake_frame());
        } else if is_discrete_press(&input) && presentation.retry_failure_early() {
            asked.contain(|| self.request_redraw_for(presentation));
        }
        let input_result = asked
            .contain(|| self.apply_admitted_input(target, presentation, input, recording, origin));
        asked.resume();
        input_result.expect("BUG: an input that did not panic was applied")
    }

    /// The rest of [`Self::apply_platform_input`] for an input `presentation` takes.
    fn apply_admitted_input(
        &self,
        target: InputTarget,
        presentation: &PresentationState,
        input: PlatformInput,
        recording: bool,
        origin: InputOrigin,
    ) -> InputResult {
        let target_id = target.presentation;
        let Some(input) = Self::over_a_live_picture(presentation, input) else {
            // Held, it would replay on a screen the user has not seen (ADR-0602 §4).
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = target_id.as_u64(),
                "dropping pointer input over a picture whose GPU device was given up"
            );
            return InputResult::default();
        };
        if !begins_contact(&input) {
            return self.journal_and_route(target, presentation, input, recording, origin);
        }
        self.pressed.set(true);
        // A press anywhere in the presentation, the composing field included,
        // commits the composition before the press is held or hit-tested, so
        // its handlers (a "Save" button) see the text the user sees (ADR-0142
        // item 4). The commit runs owner code, which may close the
        // presentation: the press then goes nowhere. Pointer input that code
        // sends this presentation is not a second contact ahead of this one,
        // and is dropped. The commit's failure is the first, raised once the
        // press was dispatched.
        let mut committed = FirstPanic::new();
        // Read before any of the application's code runs: a popup the press opens stays.
        let popups = self.popups_outside(Some(target_id));
        {
            let _commit = PressCommit::begin(&self.press_commit, target_id);
            // Completing a composition runs contained before the press dispatches.
            committed.contain(|| {
                presentation.text_input().complete_composition();
            });
            committed.absorb(self.dismiss_popups_for_a_press(popups));
        }
        // Input routing runs contained so the press commit is released.
        let mut routing_failure = FirstPanic::new();
        let routed = routing_failure.contain(|| {
            if self.input_dropped_for(presentation, target.surface, &input) {
                InputResult::default()
            } else {
                self.journal_and_route(target, presentation, input, recording, origin)
            }
        });
        match (committed.is_held(), routed) {
            (false, Some(applied)) => applied,
            (false, None) => routing_failure
                .into_caught()
                .expect("BUG: a failed routing holds its failure")
                .raise(),
            (true, _) => {
                committed.absorb(routing_failure);
                committed
                    .into_caught()
                    .expect("BUG: the commit's failure stays first")
                    .raise()
            }
        }
    }

    /// `input` without the pointer events that aim at a frozen picture of `presentation`, or go
    /// on with a gesture that did (ADR-0602 §4); `None` when nothing is left of it.
    fn over_a_live_picture(
        presentation: &PresentationState,
        input: PlatformInput,
    ) -> Option<PlatformInput> {
        let drops = |event: &PointerEvent| {
            let dropped = (presentation.frozen_picture()).drops(event, presentation.gestures());
            // A modifier held for a click that goes nowhere is no tap of that key.
            if dropped && goes_with_a_key(event) {
                presentation.focus_manager().interrupt_tap();
            }
            dropped
        };
        match input {
            PlatformInput::Pointer(event) => {
                (!drops(&event)).then_some(PlatformInput::Pointer(event))
            }
            PlatformInput::PointerFrame(frame) => {
                let mut events = frame.into_events();
                events.retain(|event| !drops(event));
                flui_platform::PointerFrame::try_new(events)
                    .ok()
                    .map(PlatformInput::PointerFrame)
            }
            other => Some(other),
        }
    }

    /// `input` for `presentation` goes nowhere. An OS drag that left or dropped there is still
    /// over: the drag hears so, since the source of a drop waits to be told how it ended.
    fn refuse_drag(&self, presentation: PresentationId, input: &PlatformInput) {
        if let PlatformInput::DragDrop(event) = input {
            self.drag.refuse(presentation, event);
        }
    }

    /// Whether `presentation` takes no input of any kind any more: it is closing, or the host detached.
    fn refuses_input(&self, presentation: &PresentationState) -> bool {
        presentation.closing_requested.get()
            || self.host_lifecycle.get() == HostLifecycle::Observed(AppLifecycleState::Detached)
    }

    /// Whether `input` for `presentation`, reported by `surface` of its window,
    /// is dropped: the presentation is closing, the host detached, its
    /// lifecycle refuses this kind, or it is pointer input on a popup or an embedded
    /// surface that shows no subtree (released, or never bound by
    /// [`Self::embed_surface`]), whose coordinates name nothing.
    fn input_dropped_for(
        &self,
        presentation: &PresentationState,
        surface: InputSurface,
        input: &PlatformInput,
    ) -> bool {
        let dropped = self.refuses_input(presentation)
            || input_dropped_by_lifecycle(presentation.lifecycle(), input);
        if dropped {
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation.id().as_u64(),
                lifecycle = ?presentation.lifecycle(),
                input_kind = input_kind(input),
                "dropping input due to presentation lifecycle"
            );
            return true;
        }
        let pointer = matches!(
            input,
            PlatformInput::Pointer(_) | PlatformInput::PointerFrame(_)
        );
        if pointer && surface != InputSurface::Window && !presentation.shows_surface(surface) {
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation.id().as_u64(),
                surface = ?surface,
                input_kind = input_kind(input),
                "dropping pointer input on a surface that shows no subtree"
            );
            return true;
        }
        false
    }

    /// Journal `input` from `origin` for an agent, then route it at `target`.
    fn journal_and_route(
        &self,
        target: InputTarget,
        presentation: &PresentationState,
        input: PlatformInput,
        recording: bool,
        origin: InputOrigin,
    ) -> InputResult {
        let journal = self.agent_side.get().map(|agent| {
            agent.journal_input(
                self,
                presentation,
                target.surface,
                &input,
                origin == InputOrigin::Agent,
            )
        });
        let (journalled_before, mut first) = journal.unwrap_or_else(|| (0, FirstPanic::new()));
        let input_result = first.contain(|| {
            self.route_platform_input(target, presentation, input, recording, journalled_before)
        });
        first.resume();
        input_result.expect("BUG: input whose routing panicked resumed the panic")
    }

    /// Route `input`, which `presentation` accepts, at `target`.
    /// `journalled_before` is how far the presentation's input journal had
    /// come before it.
    fn route_platform_input(
        &self,
        target: InputTarget,
        presentation: &PresentationState,
        input: PlatformInput,
        recording: bool,
        journalled_before: u64,
    ) -> InputResult {
        let surface = target.surface;
        // Telemetry: stamp this event's arrival on the RESOLVED target's own
        // clock (never a wall-clock read) before dispatch, so a consumer can
        // later attribute a produced frame's latency back to this specific
        // input — see `FrameClock::stamp_input_epoch`'s own doc. Stamped
        // INSIDE each arm below, only for a kind this method actually
        // routes (every arm that stamps also calls `request_redraw_for`,
        // its own contribution to demand) — never for a capability snapshot,
        // which is session state and requests no frame. Stamping an event
        // this method does not route would leave a phantom epoch sitting in
        // the ring until eviction, attributed to whichever unrelated frame
        // happens to produce next.
        match input {
            PlatformInput::Ime(ime_event) => {
                let clock = presentation.clock();
                clock.stamp_input_epoch(clock.now());
                let dispatch = Self::dispatch_after_pending_motion(presentation, || {
                    presentation.text_input().dispatch(&ime_event);
                });
                self.finish_addressed_input_dispatch(presentation, dispatch);
                InputResult::default()
            }
            PlatformInput::Pointer(pointer_event) => {
                // Here and not as it is routed: a held one is routed after
                // the keys that follow it.
                if goes_with_a_key(&pointer_event) {
                    presentation.focus_manager().interrupt_tap();
                }
                if Self::holds_pointer(presentation) {
                    presentation.hold_input(!self.holds_input(presentation));
                    let pointer_id =
                        flui_interaction::events::PointerEventExt::pointer_id(&pointer_event);
                    let has_active_contact_sequence =
                        pointer_id.is_some_and(|id| presentation.gestures().has_hit_test(id));
                    let row = recording
                        .then(|| self.held_input_row(presentation, surface, &pointer_event));
                    presentation
                        .held_pointer_input()
                        .borrow_mut()
                        .append_recorded(
                            surface,
                            pointer_event,
                            has_active_contact_sequence,
                            row,
                            journalled_before,
                        );
                    return InputResult {
                        held: true,
                        ..InputResult::default()
                    };
                }
                let mut sequence = None;
                let mut dispatch = FirstPanic::new();
                match Self::dispatch_pointer_event_entered(presentation, surface, &pointer_event) {
                    Ok(dispatched) => sequence = dispatched,
                    Err(caught) => dispatch.absorb(FirstPanic::from(caught)),
                }
                self.finish_addressed_input_dispatch(presentation, dispatch);
                InputResult {
                    sequence,
                    ..InputResult::default()
                }
            }
            PlatformInput::PointerFrame(frame) => {
                if frame.events().iter().any(goes_with_a_key) {
                    presentation.focus_manager().interrupt_tap();
                }
                if Self::holds_pointer(presentation) {
                    presentation.hold_input(!self.holds_input(presentation));
                    // Without a committed tree the events wait one by one,
                    // each with its own row: what is held is replayed in
                    // order once the tree commits.
                    let mut input_result = InputResult::default();
                    for event in frame.into_events() {
                        let held = self.route_platform_input(
                            target,
                            presentation,
                            PlatformInput::Pointer(event),
                            recording,
                            journalled_before,
                        );
                        input_result.held |= held.held;
                        input_result.handled |= held.handled;
                    }
                    return input_result;
                }
                let mut sequence = None;
                let mut first_panic = FirstPanic::new();
                // The pointer frame runs contained so deferred work still runs; the
                // events' own failures are recorded into `first_panic` as they come.
                let mut frame_failure = FirstPanic::new();
                frame_failure.contain(|| {
                    presentation.gestures().pointer_frame(|| {
                        for event in frame.events() {
                            match Self::route_pointer_event_entered(
                                presentation,
                                surface,
                                event,
                                false,
                            ) {
                                Ok(dispatched) => sequence = sequence.or(dispatched),
                                Err(caught) => first_panic.absorb(FirstPanic::from(caught)),
                            }
                        }
                    });
                });
                first_panic.absorb(frame_failure);
                // Deferred arena resolutions run contained after the pointer frame.
                first_panic.contain(|| {
                    presentation.gestures().drain_deferred_arena_resolutions();
                });
                self.finish_addressed_input_dispatch(presentation, first_panic);
                InputResult {
                    sequence,
                    ..InputResult::default()
                }
            }
            PlatformInput::Keyboard(keyboard_event) => {
                // A key let go during a drag was held for the drag.
                if presentation.gestures().active_pointer_count() > 0 {
                    presentation.focus_manager().interrupt_tap();
                }
                let clock = presentation.clock();
                clock.stamp_input_epoch(clock.now());
                let mut handled = false;
                let graph = (presentation.widgets())
                    .with_build_owner(flui_view::__runtime::BuildOwner::writer_source);
                let dispatch = Self::dispatch_after_pending_motion(presentation, || {
                    // Escape cancels the drags of this window before focus
                    // sees it, as an OS drag loop does, unless an input
                    // method is composing: then it is the method's (ADR-0211).
                    handled = is_escape_press(&keyboard_event)
                        && self.drag.cancel_on_escape(presentation.id());
                    if !handled {
                        // A menu a key opens takes the pointer by that press (ADR-0536 §8).
                        let press = keyboard_event.press();
                        handled = flui_view::__runtime::answer_press(&graph, press, || {
                            (presentation.focus_manager())
                                .dispatch_key_event(&keyboard_event)
                                .is_handled()
                        });
                    }
                    if !handled && is_unmodified_back_press(&keyboard_event) {
                        handled = presentation.url_owner.pop_back();
                    }
                });
                if says_a_key(&keyboard_event) {
                    // A handler that panicked had taken the key.
                    let taken = handled || dispatch.is_held();
                    // The log's subscriber hears it too, with no borrow of the owner held.
                    flui_view::__runtime::trail_key(&graph, taken);
                }
                self.finish_addressed_input_dispatch(presentation, dispatch);
                InputResult {
                    handled,
                    ..InputResult::default()
                }
            }
            PlatformInput::DragDrop(drag_drop_event) => {
                let drag_drop_kind = drag_drop_kind(&drag_drop_event);
                let frozen = presentation.frozen_picture().is_frozen();
                if frozen
                    && matches!(
                        drag_drop_event,
                        DragDropEvent::Dropped { .. } | DragDropEvent::Exited { .. }
                    )
                {
                    // Nobody takes a drop aimed at a picture the application left.
                    let dispatch = Self::dispatch_after_pending_motion(presentation, || {
                        self.drag.refuse(presentation.id(), &drag_drop_event);
                    });
                    self.finish_addressed_input_dispatch(presentation, dispatch);
                    return InputResult::default();
                }
                // A hover then is over nothing, which needs no tree on screen.
                let committed =
                    frozen || presentation.frame_commit_state() == FrameCommitState::Committed;
                // The tree a hit test would read is not on screen: an enter or a move waits for
                // that tree's commit, as pointer input does, while a drop and
                // a leave the OS already acted on are delivered now (ADR-0211 §16, ADR-0305 §4).
                let drag_drop_event = if committed {
                    drag_drop_event
                } else {
                    let first = !self.holds_input(presentation);
                    let Some(now) = self.drag.hold(presentation.id(), drag_drop_event) else {
                        presentation.hold_input(first);
                        tracing::trace!(
                            drag_drop_kind,
                            "drag-and-drop input held for the frame that shows the tree"
                        );
                        return InputResult::default();
                    };
                    now
                };
                // An OS drag over this window: the receivers under it answer, and the
                // answers reach the OS as drop feedback (ADR-0211 §5). Like the
                // other routed kinds it requests a frame, since a receiver may restyle.
                tracing::trace!(drag_drop_kind, "drag-and-drop input delivered");
                let clock = presentation.clock();
                clock.stamp_input_epoch(clock.now());
                // Hovers still held from before the window showed its tree move first, so the
                // events of one window reach its receivers in order. A drop is not preceded by
                // them: it lands where the OS's answer came from, and a held position goes with it.
                let release_first = committed
                    && matches!(
                        drag_drop_event,
                        DragDropEvent::Entered { .. } | DragDropEvent::Moved { .. }
                    );
                let mut delivery = FirstPanic::new();
                let dispatch = Self::dispatch_after_pending_motion(presentation, || {
                    // Each step's hit test ran before the receivers it found were told, and an
                    // earlier step's failure comes before a later one's.
                    if release_first {
                        self.release_held_drags_contained(presentation, &mut delivery);
                    }
                    let mut hit_panic = FirstPanic::new();
                    let mut delivered = FirstPanic::new();
                    delivered.contain(|| {
                        self.drag.deliver(
                            presentation.id(),
                            drag_drop_event,
                            &mut |position, kind| {
                                Self::drag_hit_test(presentation, position, kind, &mut hit_panic)
                            },
                        );
                    });
                    hit_panic.absorb(delivered);
                    delivery.absorb(hit_panic);
                });
                // A failure flushing pending motion came before the delivery's.
                let mut dispatch = dispatch;
                dispatch.absorb(delivery);
                self.finish_addressed_input_dispatch(presentation, dispatch);
                InputResult::default()
            }
            PlatformInput::Capabilities(capabilities) => {
                // Not stamped and no frame requested: a capability snapshot or
                // change is session state, not an interaction (ADR-0213).
                tracing::debug!(?capabilities, "input capabilities received");
                InputResult::default()
            }
        }
    }

    /// The hit-test path under `position` in the tree of `presentation`'s window for a drag's
    /// pointer of `kind`, innermost first; a render object's panic in the test is recorded into
    /// `hit_panic`. An OS drag belongs to the window whatever surface reported it
    /// ([`Self::input_target`]), so its positions are the window's. A busy tree answers nothing
    /// rather than "over nothing", which would make every receiver leave.
    fn drag_hit_test(
        presentation: &PresentationState,
        position: flui_foundation::geometry::Offset<f64>,
        kind: flui_interaction::events::PointerKind,
        hit_panic: &mut FirstPanic,
    ) -> Option<Vec<flui_interaction::pointer::HitTestEntry>> {
        if presentation.frozen_picture().is_frozen() {
            // The picture no longer follows the application: a drag is over nothing until
            // the device returns (ADR-0602 §4).
            return Some(Vec::new());
        }
        let mut result = presentation.gestures().hit_paths().path();
        // An OS drag event names no time: the tracks are read at the tick of now.
        let query = presentation.pointer_hit_query(kind, None);
        let shown = presentation
            .renderer()
            .hit_test_with_popups(&mut result, position, query);
        match shown {
            ViewHitTest::Answered { panic } => {
                if let Some(payload) = panic {
                    hit_panic.absorb(FirstPanic::from(payload));
                }
                Some(result.path().to_vec())
            }
            ViewHitTest::TreeBusy => None,
        }
    }

    /// Whether pointer input of `presentation` waits for the tree on screen, or for what waits
    /// already.
    fn holds_pointer(presentation: &PresentationState) -> bool {
        presentation.frame_commit_state() != FrameCommitState::Committed
            || !presentation.held_pointer_input().borrow().is_empty()
    }

    /// The platform's own gesture for dragging completed on `press` in `presentation_id`'s
    /// window (ADR-0586): the request of the drag that leaves with it, or `None`, which leaves
    /// the press as it was.
    ///
    /// The motion of the press that waits for a frame is delivered first, so a scroll it
    /// starts keeps the press. `None` too while the window's pointer input is held back.
    ///
    /// # Panics
    ///
    /// With the first panic of the application's code; a drag it had started ends cancelled.
    pub fn lift(&self, presentation_id: PresentationId, press: PressId) -> Option<OsDragRequest> {
        self.enter(|ui_runtime| {
            let presentation = ui_runtime.presentations.get(presentation_id)?;
            if ui_runtime.refuses_input(presentation) || Self::holds_pointer(presentation) {
                return None;
            }
            let mut lifted = None;
            let mut dispatch = Self::dispatch_after_pending_motion(presentation, || {
                lifted = ui_runtime
                    .drag
                    .lift(presentation_id, press, presentation.gestures());
            });
            if dispatch.is_held() {
                let unanswered = lifted.take();
                // Its end hook ends the session, telling the source.
                dispatch.contain(|| drop(unanswered));
            }
            ui_runtime.finish_addressed_input_dispatch(presentation, dispatch);
            lifted
        })
    }

    /// Whether `presentation` holds input for a commit: pointer events, or the hover of an OS drag.
    pub(super) fn holds_input(&self, presentation: &PresentationState) -> bool {
        !presentation.held_pointer_input().borrow().is_empty()
            || self.drag.held_count(presentation.id()) > 0
    }

    /// Move the OS drag hovers `presentation` held for a commit it has had (ADR-0211 §16).
    /// Requests a frame once something was delivered, since a receiver may restyle.
    pub(super) fn release_committed_held_drags(&self, presentation: &PresentationState) {
        let has_held = self.drag.held_count(presentation.id()) > 0;
        let has_resting = self.drag.resting_offer_count(presentation.id()) > 0;
        if !has_held && !has_resting {
            return;
        }
        let clock = presentation.clock();
        if has_held {
            clock.stamp_input_epoch(clock.now());
            let mut release = FirstPanic::new();
            self.release_held_drags_contained(presentation, &mut release);
            self.finish_addressed_input_dispatch(presentation, release);
        }
        if self.drag.resting_offer_count(presentation.id()) > 0 {
            let mut hit_panic = FirstPanic::new();
            let mut recheck = FirstPanic::new();
            let mut changed = false;
            recheck.contain(|| {
                changed =
                    self.drag
                        .recheck_resting_offers(presentation.id(), &mut |position, kind| {
                            Self::drag_hit_test(presentation, position, kind, &mut hit_panic)
                        });
            });
            hit_panic.absorb(recheck);
            if changed {
                self.finish_addressed_input_dispatch(presentation, hit_panic);
            } else {
                hit_panic.resume();
            }
        }
    }

    /// Move each OS drag hover `presentation` holds, one at a time, into `failures`: a hover's
    /// hit test ran before the receivers it found were told, and each hover's failures come
    /// before the next one's.
    fn release_held_drags_contained(
        &self,
        presentation: &PresentationState,
        failures: &mut FirstPanic,
    ) {
        // One step per hover held now: each takes its position before a receiver runs, and a
        // step that fails before taking one cannot repeat forever.
        for _ in 0..self.drag.held_count(presentation.id()) {
            let mut hit_panic = FirstPanic::new();
            let mut released = FirstPanic::new();
            released.contain(|| {
                self.drag
                    .release_next_held(presentation.id(), &mut |position, kind| {
                        Self::drag_hit_test(presentation, position, kind, &mut hit_panic)
                    });
            });
            hit_panic.absorb(released);
            failures.absorb(hit_panic);
        }
    }

    /// The already resolved presentation owns both the measured prefix and the
    /// accepted observing input, even if motion changes the active focus owner.
    pub(super) fn dispatch_after_pending_motion(
        presentation: &PresentationState,
        dispatch: impl FnOnce(),
    ) -> FirstPanic {
        // Pending input flushes contained so dispatch still runs.
        let mut first = FirstPanic::new();
        first.contain(|| {
            presentation.gestures().flush_pending_input();
        });
        // Deferred arena resolutions run contained so dispatch still runs.
        first.contain(|| {
            presentation.gestures().drain_deferred_arena_resolutions();
        });
        // The dispatch runs contained so the first input panic is kept.
        first.contain(dispatch);
        first
    }

    /// Dispatch `pointer_event` on `surface` of `presentation`'s window;
    /// the input sequence it belonged to, or the first panic.
    pub(super) fn dispatch_pointer_event_entered(
        presentation: &PresentationState,
        surface: InputSurface,
        pointer_event: &PointerEvent,
    ) -> Result<Option<InputSequenceId>, CaughtPanic> {
        Self::route_pointer_event_entered(presentation, surface, pointer_event, true)
    }

    /// [`dispatch_pointer_event_entered`](Self::dispatch_pointer_event_entered),
    /// leaving the lone-member wins the event deferred to the caller when
    /// `drain_deferred` is false: a pointer frame drains them once, after its
    /// last event.
    fn route_pointer_event_entered(
        presentation: &PresentationState,
        surface: InputSurface,
        pointer_event: &PointerEvent,
        drain_deferred: bool,
    ) -> Result<Option<InputSequenceId>, CaughtPanic> {
        let clock = presentation.clock();
        clock.stamp_input_epoch(clock.now());
        // The pointer's kind reaches hit testing, so an expanded hit area
        // sizes its minimum target for this kind of contact (ADR-0212 §4).
        let kind = flui_interaction::events::PointerEventExt::pointer_kind(pointer_event)
            .unwrap_or(flui_interaction::events::PointerKind::Unknown);
        // A down, a hover, a move or a wheel is hit where the frame on screen at its time drew
        // each moving node: the tick of the presentation's cadence at the event's time
        // (ADR-0439 §4).
        let query = presentation.pointer_hit_query(
            kind,
            flui_interaction::events::PointerEventExt::time(pointer_event),
        );
        // A press decides the input modality before anything it reaches can
        // move focus: focus a click moves is not shown.
        let mut modality_panic = FirstPanic::new();
        if pointer_pressed(pointer_event) {
            // A focus manager's note runs contained so the event still routes.
            modality_panic.contain(|| {
                presentation.focus_manager().note_pointer_input();
            });
        }
        let mut sequence = None;
        // A render object that panicked in the hit test is a miss there; its
        // panic is reported once the event reached the rest of the path.
        let mut hit_panic = None;
        // Event routing runs contained so the hit panic is reported after.
        let mut routing_panic = FirstPanic::new();
        routing_panic.contain(|| {
            let outcome =
                presentation
                    .gestures()
                    .dispatch_pointer_on(surface, pointer_event, |position| {
                        let mut result = presentation.gestures().hit_paths().path();
                        let offset =
                            flui_foundation::geometry::Offset::new(position.dx, position.dy);
                        // An embedded surface's positions are local to the subtree it
                        // shows, so the surface names the tree walked.
                        let mut cut = match presentation.hit_test_surface(
                            surface,
                            &mut result,
                            offset,
                            query,
                        ) {
                            ViewHitTest::Answered { panic } => {
                                let cut = panic.is_some();
                                hit_panic = panic;
                                cut
                            }
                            ViewHitTest::TreeBusy => {
                                tracing::debug!("pointer hit test found the render tree busy");
                                return DownHit::Unanswered;
                            }
                        };
                        if !result.is_empty() {
                            tracing::debug!(hits = result.len(), "Hit test found targets");
                        }
                        // The tap regions around an embedded surface's subtree are not on its
                        // path; a down reads their marks (ADR-0424 §3).
                        let mut enclosing = EnclosingMarks::new();
                        if matches!(pointer_event, PointerEvent::Down(_)) {
                            match presentation.enclosing_marks(surface, &mut enclosing) {
                                ViewHitTest::Answered {
                                    panic: Some(payload),
                                } => {
                                    cut = true;
                                    match hit_panic {
                                        None => hit_panic = Some(payload),
                                        Some(_) => drop(payload),
                                    }
                                }
                                ViewHitTest::Answered { panic: None } => {}
                                ViewHitTest::TreeBusy => return DownHit::Unanswered,
                            }
                        }
                        DownHit::Answered {
                            path: result,
                            enclosing,
                            cut,
                        }
                    });
            sequence = outcome.sequence();
            if let Some(sequence) = sequence {
                tracing::trace!(sequence = sequence.get(), "pointer input dispatched");
            }
        });
        let mut deferred_panic = FirstPanic::new();
        if drain_deferred {
            // Deferred arena resolutions run contained after the frame.
            deferred_panic.contain(|| {
                presentation.gestures().drain_deferred_arena_resolutions();
            });
        }

        // The back button (X1) is also the Back key, after its pointer event
        // reached the widgets under it.
        let mut back_panic = FirstPanic::new();
        if let Some((state, time)) = back_button_change(pointer_event) {
            // The Back key's handlers run contained after the pointer event.
            back_panic.contain(|| {
                let handled = presentation
                    .focus_manager()
                    .dispatch_pointer_back(state, time)
                    .is_handled();
                if !handled && matches!(state, KeyState::Down(_)) {
                    let _ = presentation.url_owner.pop_back();
                }
            });
        }

        let mut first_panic = modality_panic;
        if let Some(payload) = hit_panic {
            first_panic.absorb(FirstPanic::from(payload));
        }
        first_panic.absorb(routing_panic);
        first_panic.absorb(deferred_panic);
        first_panic.absorb(back_panic);
        match first_panic.into_caught() {
            Some(caught) => Err(caught),
            None => Ok(sequence),
        }
    }

    /// The pointer entered (`true`) or left (`false`) `presentation_id`'s
    /// native window. Leave sweeps that presentation's hover state —
    /// `MouseRegion::on_exit` fires for every hovered region and the cursor
    /// resets — then pumps a frame so the un-hovered visuals actually paint.
    /// Enter is a no-op: the next pointer move re-primes hover from a fresh
    /// hit test on its own. A stale or unknown `presentation_id` is a traced
    /// no-op, the same posture as every other addressed signal.
    pub fn handle_window_hover_addressed(&self, presentation_id: PresentationId, inside: bool) {
        if inside {
            return;
        }
        let Some(presentation) = self.presentations.get(presentation_id) else {
            tracing::trace!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation_id.as_u64(),
                "dropping a window-hover signal for a presentation this ui_runtime no longer hosts"
            );
            return;
        };
        if presentation.has_begun_closing() {
            return;
        }
        presentation
            .held_pointer_input()
            .borrow_mut()
            .drop_window_hovers();
        // The frame that paints the regions the pointer left is owed when one of them panics too.
        let mut left = FirstPanic::new();
        left.contain(|| presentation.gestures().handle_pointer_left_window());
        self.finish_addressed_input_dispatch(presentation, left);
    }

    /// Unwrap [`HostInput::Accessibility`](crate::HostInput::Accessibility):
    /// decode `request` and invoke it through `presentation_id`'s semantics
    /// owner. Returns whether a handler ran.
    ///
    /// An assistive action is an input sequence of its own: its identity comes
    /// from the presentation's gesture binding, never a second mint (ADR-0207
    /// §4). A request FLUI cannot route (an unknown node, an action with no
    /// counterpart, a stale snapshot, a closed presentation) is a traced
    /// drop, since screen readers may act on a snapshot that is gone.
    pub fn dispatch_accessibility(
        &self,
        presentation_id: PresentationId,
        request: &accesskit::ActionRequest,
    ) -> bool {
        if !self.begin_recorded_input() {
            return self.apply_accessibility(presentation_id, request).handled;
        }
        let input_result = catch(|| self.apply_accessibility(presentation_id, request));
        // A request no handler ran for is recorded as unhandled, as a key is,
        // so a replay tells a dropped action from one that ran.
        let (outcome, sequence) = match &input_result {
            Ok(input_result) if !input_result.handled => {
                (crate::owner::InputOutcome::Unhandled, input_result.sequence)
            }
            Ok(input_result) => (crate::owner::InputOutcome::Handled, input_result.sequence),
            Err(_) => (crate::owner::InputOutcome::Handled, None),
        };
        self.record_dispatched(
            presentation_id,
            InputSurface::Window,
            crate::HostInput::Accessibility(request.clone()),
            outcome,
            sequence,
        );
        input_result.map_or_else(|caught| caught.raise(), |input_result| input_result.handled)
    }

    /// Move the assistive technology's cursor in `presentation_id`, as its
    /// adapter reported, and tell the subtrees it left and entered. Recorded
    /// as [`HostInput::AssistiveFocus`](crate::HostInput::AssistiveFocus).
    /// `false` when the presentation is gone.
    pub fn dispatch_assistive_focus(
        &self,
        presentation_id: PresentationId,
        node: Option<accesskit::NodeId>,
    ) -> bool {
        let recording = self.begin_recorded_input();
        let applied = catch(|| {
            let Some(presentation) = self.presentations.get(presentation_id) else {
                tracing::trace!(
                    stamped_presentation_id = presentation_id.as_u64(),
                    "dropping an assistive focus move for a presentation this ui_runtime no longer hosts"
                );
                return false;
            };
            // A zero id names no node: the cursor is in no subtree.
            let node = node.and_then(|node| flui_semantics::AccessibilityNodeId::from_u64(node.0));
            // The handlers run once the pipeline is no longer borrowed.
            let change = presentation
                .pipeline()
                .with_mut(|pipeline| pipeline.move_assistive_focus(node));
            change.invoke();
            true
        });
        if recording {
            let outcome = match &applied {
                Ok(false) => crate::owner::InputOutcome::Unhandled,
                _ => crate::owner::InputOutcome::Handled,
            };
            self.record_dispatched(
                presentation_id,
                InputSurface::Window,
                crate::HostInput::AssistiveFocus(node),
                outcome,
                None,
            );
        }
        applied.unwrap_or_else(|caught| caught.raise())
    }

    fn apply_accessibility(
        &self,
        presentation_id: PresentationId,
        request: &accesskit::ActionRequest,
    ) -> InputResult {
        let Some(presentation) = self.presentations.get(presentation_id) else {
            tracing::trace!(
                stamped_presentation_id = presentation_id.as_u64(),
                "dropping an accessibility action for a presentation this ui_runtime no longer hosts"
            );
            return InputResult::default();
        };
        // One that names nothing any more is an act of the user all the same.
        let mut asked = FirstPanic::new();
        if presentation.frozen_picture().note_act() {
            asked.contain(|| self.wake_frame());
        }
        let input_result = asked.contain(|| Self::perform_accessibility(presentation, request));
        asked.resume();
        input_result.expect("BUG: an action that did not panic was applied")
    }

    fn perform_accessibility(
        presentation: &PresentationState,
        request: &accesskit::ActionRequest,
    ) -> InputResult {
        let decoded = match presentation
            .pipeline()
            .with(|pipeline| pipeline.decode_semantics_action(request))
        {
            Ok(decoded) => decoded,
            Err(
                error @ (flui_semantics::ActionDecodeError::UnknownTarget(_)
                | flui_semantics::ActionDecodeError::UnknownTree(_)),
            ) => {
                tracing::warn!(%error, "dropping accessibility action out of contract");
                return InputResult::default();
            }
            Err(error) => {
                tracing::trace!(%error, "dropping undecodable accessibility action");
                return InputResult::default();
            }
        };
        let sequence = match presentation
            .gestures()
            .begin_contactless(flui_interaction::binding::ContactlessSource::Assistive)
        {
            Ok(sequence) => {
                tracing::trace!(
                    sequence = sequence.id.get(),
                    "assistive input sequence started"
                );
                Some(sequence.id)
            }
            Err(error) => {
                tracing::debug!(%error, "assistive action runs without a sequence id");
                None
            }
        };
        // A scroll the action drives names its deltas by this sequence.
        let dispatched = match sequence {
            Some(id) => presentation
                .gestures()
                .dispatch_contactless(id, || presentation.dispatch_semantics_action(decoded)),
            None => presentation.dispatch_semantics_action(decoded),
        };
        let handled = match dispatched {
            Ok(_) => true,
            Err(error) => {
                tracing::trace!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } = presentation.id().as_u64(),
                    ?error,
                    "dropping semantics action against a stale snapshot"
                );
                false
            }
        };
        InputResult {
            handled,
            sequence,
            held: false,
        }
    }

    /// Note the request of the frame about to be delivered to `presentation_id`
    /// (`HostInput::Frame`): that frame samples resampled motion at its vsync, on
    /// the event timeline, instead of at the frame clock's own reading.
    ///
    /// This is where a [`HostInput::Frame`](crate::HostInput::Frame) is
    /// recorded; the verdicts the frame makes follow it when the pump ends.
    /// A presentation report the request carries names the frame it describes
    /// (ADR-0347): one naming another presentation's frame, an incarnation
    /// the window no longer presents, is dropped, from the frame clock and the
    /// recording alike. A request whose platform discarded what the window
    /// showed ([`FrameRequest::content_lost`]) has the frame draw the whole window
    /// from the held scene; the recording keeps no
    /// mark of it, since it changes where the frame draws and nothing of the
    /// tree's state. The grant a request carries
    /// ([`FrameRequest::present_grant`]) is held by the window's handle, where
    /// the application reads it; the recording keeps none, since no swapchain
    /// stands behind a replayed frame.
    ///
    /// The showing the report names reaches the frame clock and a running
    /// performance span first, so a `perf.stop` the inbox holds counts the frame
    /// shown before it, and a drain that panics cannot drop the showing the clock
    /// already took. The command inbox is drained next. The frame applies what it
    /// holds (assistive requests among it) before it renders, so their rows
    /// precede the frame's row and a replay applies them before rendering it too.
    /// A drain failure is resumed after the frame's row is recorded.
    pub fn note_frame_request(&self, presentation_id: PresentationId, request: FrameRequest) {
        self.frame_wait.start_over();
        let mut request = request;
        // A report names the frame it describes: one of another presentation (an incarnation
        // this window no longer presents) is no report of this one's frames.
        let address = flui_foundation::PresentationAddress {
            ui_runtime_id: self.id,
            presentation_id,
        };
        let foreign = request
            .presented
            .filter(|presented| presented.frame.address != address);
        if foreign.is_some() {
            request.presented = None;
        }
        // The report names the frame it describes by its stamp, so the frame's telemetry gets the
        // time it was shown, on the presentation's clock (ADR-0347): its inputs' latency then
        // ends where the user saw them, not at the submit.
        let shown = request.presented.and_then(|presented| {
            let presentation = self.presentations.get(presentation_id)?;
            let at =
                flui_interaction::__runtime::wake_instant(presentation.gestures(), presented.at)?;
            presentation.clock().record_shown(presented.frame.epoch, at)
        });
        if let Some(shown) = &shown
            && let Some(agent) = self.agent_side.get()
        {
            agent.frame_shown(self, presentation_id, shown);
        }
        let drained = catch(|| {
            // Frames that did not come do again. That asks for one more through the platform's
            // hook, which may panic as a drained command does; the inbox drains all the same.
            let mut first = FirstPanic::new();
            first.contain(|| self.scheduler.frame_given());
            first.contain(|| self.drain_commands());
            first.resume();
        })
        .err();
        let recording = self.begin_recorded_input();
        if let Some(presentation) = self.presentations.get(presentation_id) {
            presentation.frame_request.set(Some(request));
            Self::note_frame_interval(presentation, &request);
            // What the window's last presented frame was presented with reaches the application
            // through its window's handle (ADR-0462 §3); a request with none keeps the last.
            if let Some(grant) = request.present_grant {
                let window = presentation.window_control.borrow().clone();
                if let Some(window) = window {
                    window.note_present_grant(grant);
                }
            }
            // A frame of a covered window's own window, its owed instant come, serves the frame
            // it owes (ADR-0389): the window asked for it through its timed request.
            presentation.note_owed_frame_served();
            if request.content_lost {
                self.redraw_lost_content(presentation);
            }
        }
        if recording {
            self.record_applied(
                presentation_id,
                crate::HostInput::Frame {
                    vsync: request.vsync,
                    target_present: request.target_present,
                    interval: request.interval,
                    presented: request.presented.map(crate::ShownFrame::from),
                },
                crate::owner::InputOutcome::Handled,
            );
        }
        if let Some(caught) = drained {
            caught.raise();
        }
        if let Some(shown) = shown {
            // Last, as the debug line below: a subscriber is user code.
            Self::emit_frame_shown(&shown);
        }
        if let Some(foreign) = foreign {
            // Last, with the presentation let go and the drain's failure resumed: a subscriber
            // is user code.
            tracing::debug!(
                target: "flui.present",
                epoch = foreign.frame.epoch.get(),
                "a presentation report of another presentation's frame is dropped"
            );
        }
    }

    /// Record that `presentation_id`'s native window just gained OS focus —
    /// [`FocusCoordinator::note_focus_gained`]'s sole write side. A stale or
    /// unknown `presentation_id` (already closed, or a forged/mixed address)
    /// is a traced no-op: focus arbitration never points at a presentation
    /// this UI runtime does not currently host.
    pub(crate) fn notify_presentation_focus_gained(&self, presentation_id: PresentationId) {
        if self.presentations.get(presentation_id).is_none() {
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation_id.as_u64(),
                "dropping a focus-gained notification for a presentation this ui_runtime no longer hosts"
            );
            return;
        }
        self.focus_coordinator.note_focus_gained(presentation_id);
    }
}

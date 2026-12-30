//! The pointer handlers of a field: a tap places the caret, a drag extends the
//! selection and a double tap selects a word.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

use flui_foundation::geometry::Offset;
use flui_foundation::panic::FirstPanic;
use flui_interaction::events::{PointerButton, PointerEvent, PointerEventExt};
use flui_interaction::focus::FocusNode;
use flui_interaction::gesture::GestureSettingsProvider;
use flui_interaction::pointer::{HitTestBehavior, PointerDispatch};
use flui_objects::SubtreeAnchor;
use flui_painting::typography::TextPosition;
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::PointerKind;
use flui_platform::text::store::OwnerCalls;
use flui_rendering::pipeline::PipelineCell;
use flui_view::prelude::*;

use super::handles::FieldHandles;
use super::line_keys::{is_apple, paragraph_end};
use super::obscuring::{source_position_at_global, source_word_range_at_global};
use super::press::{ContactMotion, PressRun, PressUnit, SelectionDrag};
use super::{EditableText, EditableTextState, KeyboardRequest};
use crate::surface_point::surface_point_in_root;
use crate::text::controller::TextEditingController;
use crate::text::text_store::with_editable_global;

/// Where a Shift press at `to` selects from: the end of the selection the caret is not at. On
/// Apple platforms it is the end farther from the press, so the selection only grows, and the
/// start of the text for a field that had no focus.
fn shift_anchor(
    controller: &RefCell<TextEditingController>,
    focus_node: &FocusNode,
    platform: TargetPlatform,
    to: TextPosition,
) -> usize {
    let controller = controller.borrow();
    let selection = controller.selection();
    let caret = controller.caret_byte_offset();
    let anchor = if caret == selection.start {
        selection.end
    } else {
        selection.start
    };
    if !is_apple(platform) {
        return anchor;
    }
    if !focus_node.has_primary_focus() {
        return 0;
    }
    if to.offset.abs_diff(anchor) < to.offset.abs_diff(caret) {
        caret
    } else {
        anchor
    }
}

/// Whether the caret at `end`, past the break that ends a paragraph, is below the last line a
/// field `height` tall shows, and the break itself is on that line.
fn only_the_break_is_past_the_view(
    owner: &PipelineCell,
    anchor: &SubtreeAnchor,
    end: usize,
    height: f64,
) -> bool {
    with_editable_global(owner, anchor, |editable, _| {
        let shown = |offset: usize| {
            let caret = editable.caret_rect_at(TextPosition::downstream(offset))?;
            // Half a pixel of rounding.
            Some(caret.top() >= -0.5 && caret.bottom() <= height + 0.5)
        };
        Some(shown(end.checked_sub(1)?)? && !shown(end)?)
    })
    .unwrap_or(false)
}

/// Ends the drag of a double tap's word: its handles show again for what it selected.
fn end_press(handles: &Rc<FieldHandles>, calls: &mut OwnerCalls) {
    calls.run(|| {
        let mut failure = FirstPanic::new();
        handles.press_ended(&mut failure);
        failure.resume();
    });
}

impl EditableTextState {
    /// Attach the pointer handlers that turn a tap into a caret and a drag
    /// into a selection.
    ///
    /// Split out of `build` only for size; it runs on every rebuild and holds
    /// no state of its own beyond `drag_anchor` and [`Self::presses`], shared with
    /// [`Self::wrap_double_tap_word_select`] (see its doc).
    ///
    /// # How much a press selects
    ///
    /// A press places the caret, or with Shift extends the selection to it. The second of a run
    /// of clicks selects a word, which [`Self::wrap_double_tap_word_select`] finds around this
    /// method's own return value; the ones after it are counted here from that one, by
    /// [`PressUnit::of`]. A drag goes on by what its press selected.
    pub(super) fn install_pointer_handlers(
        &self,
        field: crate::interaction::Listener,
        view: &EditableText,
        settings: GestureSettingsProvider,
        drag_anchor: Rc<Cell<Option<SelectionDrag>>>,
    ) -> crate::interaction::Listener {
        let enabled = view.enabled;
        let scrolls = !view.shown_lines().is_one();
        let obscuring = view.obscure_text.then_some(view.obscuring_character);
        let owner = self.pipeline_owner.clone();
        let anchor = self.inner_anchor.clone();
        let controller = Rc::clone(&self.controller);
        let platform = Rc::clone(&self.platform);
        let presses = Rc::clone(&self.presses);
        let reveals_caret = Rc::clone(&self.reveals_caret);
        // The first active contact owns `drag_anchor`, in SOURCE byte space,
        // the one cell `wrap_double_tap_word_select` holds too. `None` means
        // no contact of ours is down, so a move does nothing where it started
        // outside this field or arrived after a cancel.

        let resolve = {
            let controller = Rc::clone(&controller);
            move |pointer: Offset<f64>| -> Option<TextPosition> {
                let global = surface_point_in_root(owner.as_ref()?, &anchor, pointer)?;
                // Owned, not borrowed across the call: `source_text` must be
                // the CONTROLLER's source string, not `RenderEditable::
                // plain_text()` (masked on an obscured field) — see
                // `source_position_at_global`'s doc for why passing the wrong
                // one silently corrupts every obscured-field tap.
                let source_text = obscuring.map(|_| controller.borrow().value());
                source_position_at_global(
                    owner.as_ref()?,
                    &anchor,
                    global,
                    obscuring,
                    source_text.as_ref().map_or("", |value| value.as_str()),
                )
            }
        };

        // The text a press of `unit` selects at a point, and where the caret goes: the end of
        // that text, or the point's own place for a press that places the caret.
        let select_unit = {
            let resolve = resolve.clone();
            let controller = Rc::clone(&controller);
            let (owner, anchor) = (self.pipeline_owner.clone(), self.inner_anchor.clone());
            move |unit: PressUnit, pointer: Offset<f64>| -> Option<(Range<usize>, TextPosition)> {
                let at = resolve(pointer)?;
                let range = match unit {
                    PressUnit::Character => return Some((at.offset..at.offset, at)),
                    PressUnit::Word => {
                        let owner = owner.as_ref()?;
                        let global = surface_point_in_root(owner, &anchor, pointer)?;
                        let text = controller.borrow().value();
                        let obscured = obscuring.map(|_| text.as_str());
                        source_word_range_at_global(owner, &anchor, global, obscured)?
                    }
                    PressUnit::Line if obscuring.is_none() => {
                        with_editable_global(owner.as_ref()?, &anchor, |editable, _| {
                            editable.line_range_at(at)
                        })?
                    }
                    PressUnit::Paragraph if !scrolls => {
                        0..controller.borrow().value().as_str().len()
                    }
                    PressUnit::Line | PressUnit::Paragraph => {
                        let text = controller.borrow().value();
                        let text = text.as_str();
                        // The text can have changed since the frame the point was found in.
                        let offset = text.floor_char_boundary(at.offset);
                        let end = paragraph_end(text, offset, true);
                        paragraph_end(text, offset, false)..text.len().min(end + 1)
                    }
                };
                // Upstream keeps the caret on the line that was selected, whose end is the
                // start of the next one too where it wraps.
                let end = if unit == PressUnit::Line {
                    TextPosition::upstream(range.end)
                } else {
                    TextPosition::downstream(range.end)
                };
                Some((range, end))
            }
        };

        // Selects from `from` to `to`, what a press or a move at a point of the field selected.
        // The caret of a paragraph stands past its break, at the start of the next one. When
        // that alone is below what the field shows, the field does not scroll to it: the text
        // would move under the pointer, whose next move would select what came there.
        let select = {
            let controller = Rc::clone(&controller);
            let (owner, anchor) = (self.pipeline_owner.clone(), self.inner_anchor.clone());
            let scroll = self.scroll.clone();
            move |unit: PressUnit, from: usize, to: TextPosition| {
                let ctrl = controller.borrow().clone();
                let stays = scrolls
                    && unit == PressUnit::Paragraph
                    && to.offset > from
                    && owner.as_ref().is_some_and(|owner| {
                        let height = scroll.viewport_dimension_pixels();
                        only_the_break_is_past_the_view(owner, &anchor, to.offset, height)
                    });
                ctrl.select_to(from, to);
                // A listener that moved the caret elsewhere has it shown.
                if stays && ctrl.caret_byte_offset() == to.offset {
                    reveals_caret.set(false);
                }
            }
        };

        // Places the caret under a press or a tap of the contact recorded as
        // `admitted`. The contact is recorded before any owner code runs (the
        // commit's `on_changed`, focus observers): a press they dispatch
        // finds this one and is refused, and a reentrant disablement,
        // controller replacement or cancel retires it, which the identity
        // checks here see. The place is resolved once the commit has laid the
        // text out as committed.
        let place = {
            let select_unit = select_unit.clone();
            let select = select.clone();
            let controller = Rc::clone(&controller);
            let focus_node = Rc::clone(&self.focus_node);
            let drag_anchor = Rc::clone(&drag_anchor);
            let commit = self.composition_commit();
            let platform = Rc::clone(&platform);
            move |admitted: SelectionDrag,
                  position: Offset<f64>,
                  extends: bool,
                  calls: &mut OwnerCalls| {
                // A composition in this field is committed before the caret
                // moves (ADR-0142 item 4); the press is still handled when
                // the commit's owner code fails, and that failure is resumed
                // after it.
                commit.run(calls);
                calls.run(|| {
                    if drag_anchor.get() != Some(admitted) {
                        return;
                    }
                    let Some((range, to)) = select_unit(admitted.unit, position) else {
                        drag_anchor.set(None);
                        return;
                    };
                    let extended_from =
                        extends.then(|| shift_anchor(&controller, &focus_node, platform.get(), to));
                    let anchor = extended_from.map_or((range.start, range.end), |at| (at, at));
                    let placed = SelectionDrag {
                        motion: match admitted.motion {
                            ContactMotion::Selects { held_at, .. } => {
                                ContactMotion::Selects { anchor, held_at }
                            }
                            other => other,
                        },
                        ..admitted
                    };
                    drag_anchor.set(Some(placed));
                    let _ = focus_node.request_focus();
                    if drag_anchor.get() == Some(placed) {
                        let ctrl = controller.borrow().clone();
                        if let Some(from) = extended_from {
                            ctrl.select_to(from, to);
                        } else if admitted.unit == PressUnit::Character {
                            ctrl.move_caret_to(to, false);
                        } else {
                            select(admitted.unit, range.start, to);
                        }
                    }
                });
            }
        };

        let down = {
            let settings = settings.clone();
            let presses = Rc::clone(&presses);
            let place = place.clone();
            let focus_node = Rc::clone(&self.focus_node);
            let drag_anchor = Rc::clone(&drag_anchor);
            let paste = self.clipboard_action();
            let placeholders = self.placeholder_press();
            let handles = Rc::clone(&self.touch_handles);
            let scroll = self.scroll.clone();
            move |_ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
                let PointerEvent::Down(press) = dispatch.global else {
                    return;
                };
                let Some(position) = dispatch.global.position() else {
                    return;
                };
                let touch = dispatch.global.pointer_kind() == Some(PointerKind::Touch);
                // A mouse, pen or trackpad press ends a touch's handles.
                if !touch {
                    let mut failure = FirstPanic::new();
                    handles.hide(&mut failure);
                    failure.resume();
                }
                if !enabled || drag_anchor.get().is_some() {
                    return;
                }
                let presses_before = presses.take();
                if press.button() == PointerButton::SECONDARY {
                    // The popup opens when this press's secondary tap wins the
                    // arena (`wrap_double_tap_word_select`), so an enclosing
                    // menu's tap can't open its own over it.
                    handles.menu().secondary_down(position, resolve(position));
                    return;
                }
                if press.button() == PointerButton::AUXILIARY {
                    // A middle press pastes the primary selection where it
                    // lands, on the platforms that have one, and selects
                    // nothing; elsewhere it is left to whatever else uses it.
                    if !paste.primary.is_available() {
                        return;
                    }
                    let Some(at) = resolve(position) else {
                        return;
                    };
                    let mut calls = OwnerCalls::new();
                    calls.run(|| {
                        let _ = focus_node.request_focus();
                    });
                    paste.paste_primary(&mut calls, at.offset);
                    calls.resume();
                    return;
                }
                let Some(provisional) = resolve(position) else {
                    return;
                };
                // Shift keeps where the selection began, so its press counts as a first one.
                let extends = press.modifiers.contains(Modifiers::SHIFT);
                let count = presses_before
                    .filter(|run| !extends && run.goes_on_with(press, position, &settings))
                    .map_or(1, |run| run.count + 1);
                presses.set(Some(PressRun::new(count, press, position, extends)));
                let admitted = SelectionDrag {
                    contact: press.pointer.id,
                    touch,
                    unit: PressUnit::of(count, platform.get(), !scrolls),
                    motion: if touch && scrolls {
                        // A finger that catches a field still scrolling only
                        // stops it.
                        ContactMotion::Scrolls {
                            tap: (!scroll.position().is_scrolling()).then_some(position),
                        }
                    } else {
                        ContactMotion::Selects {
                            anchor: (provisional.offset, provisional.offset),
                            held_at: (!placeholders.is_the_fields(dispatch)).then_some(position),
                        }
                    },
                };
                drag_anchor.set(Some(admitted));
                if matches!(admitted.motion, ContactMotion::Selects { .. }) {
                    let mut calls = OwnerCalls::new();
                    place(admitted, position, extends, &mut calls);
                    calls.resume();
                }
            }
        };

        // Whether a contact of `kind` that went down at `from` and is at `to`
        // moved too far to be a tap.
        let left_tap = move |kind: PointerKind, from: Offset<f64>, to: Offset<f64>| {
            settings
                .snapshot_for(kind)
                .exceeds_hit_slop(kind, to - from)
        };

        let moved = {
            let presses = Rc::clone(&presses);
            let handles = Rc::clone(&self.touch_handles);
            let drag_anchor = Rc::clone(&drag_anchor);
            let left_tap = left_tap.clone();
            move |_ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
                let contact = PointerEventExt::pointer_id(dispatch.global);
                let kind = dispatch.global.pointer_kind();
                if let Some(run) = presses.get()
                    && contact == Some(run.pointer.id)
                    && dispatch.global.position().is_none_or(|position| {
                        kind.is_none_or(|kind| left_tap(kind, run.position, position))
                    })
                {
                    presses.set(None);
                }
                let Some(drag) = drag_anchor.get() else {
                    return;
                };
                if contact != Some(drag.contact) {
                    return;
                }
                let Some(position) = dispatch.global.position() else {
                    return;
                };
                let anchor = match drag.motion {
                    ContactMotion::Selects { anchor, held_at } => {
                        if let Some(from) = held_at {
                            if kind.is_none_or(|kind| !left_tap(kind, from, position)) {
                                return;
                            }
                            drag_anchor.set(Some(SelectionDrag {
                                motion: ContactMotion::Selects {
                                    anchor,
                                    held_at: None,
                                },
                                ..drag
                            }));
                        }
                        anchor
                    }
                    ContactMotion::DragsWord { word, held_at } => {
                        let Some(from) = held_at else {
                            handles.press_moved(position);
                            return;
                        };
                        if kind.is_some_and(|kind| left_tap(kind, from, position)) {
                            drag_anchor.set(Some(SelectionDrag {
                                motion: ContactMotion::DragsWord {
                                    word,
                                    held_at: None,
                                },
                                ..drag
                            }));
                            if !handles.word_drag_started(word.0..word.1, position) {
                                drag_anchor.set(None);
                            }
                        }
                        return;
                    }
                    ContactMotion::Scrolls { tap } => {
                        if tap.is_some_and(|from| left_tap(PointerKind::Touch, from, position)) {
                            drag_anchor.set(Some(SelectionDrag {
                                motion: ContactMotion::Scrolls { tap: None },
                                ..drag
                            }));
                        }
                        return;
                    }
                };
                let Some((range, end)) = select_unit(drag.unit, position) else {
                    return;
                };
                // What the press selected stays selected; the caret follows the
                // pointer, including backwards. `select_to` is a no-op when
                // neither moved, which a move stream reports constantly.
                if drag.unit != PressUnit::Character && range.start < anchor.0 {
                    let start = TextPosition::downstream(range.start);
                    select(drag.unit, anchor.1, start);
                } else {
                    select(drag.unit, anchor.0, end);
                }
            }
        };

        // Up and cancel both end the contact. A contact left recorded after a
        // cancel makes the NEXT move, which may belong to another gesture,
        // extend a selection the user abandoned.
        let release = {
            let presses = Rc::clone(&presses);
            let drag_anchor = Rc::clone(&drag_anchor);
            let handles = Rc::clone(&self.touch_handles);
            move |_: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
                if let Some(run) = presses.get()
                    && let PointerEvent::Up(release) = dispatch.global
                    && release.pointer.id == run.pointer.id
                {
                    presses.set(Some(PressRun {
                        up: release.sample.time,
                        ..run
                    }));
                }
                let Some(drag) = drag_anchor.get().filter(|drag| {
                    Some(drag.contact) == PointerEventExt::pointer_id(dispatch.global)
                }) else {
                    return;
                };
                let mut calls = OwnerCalls::new();
                let placed = match drag.motion {
                    ContactMotion::Selects { .. } => true,
                    ContactMotion::DragsWord { held_at, .. } => {
                        drag_anchor.set(None);
                        if held_at.is_none() {
                            end_press(&handles, &mut calls);
                        }
                        false
                    }
                    ContactMotion::Scrolls { tap } => {
                        let tapped = tap.zip(dispatch.global.position());
                        match tapped.filter(|&(from, to)| !left_tap(PointerKind::Touch, from, to)) {
                            Some((_, to)) => {
                                place(drag, to, false, &mut calls);
                                drag_anchor.get() == Some(drag)
                            }
                            None => false,
                        }
                    }
                };
                drag_anchor.set(None);
                // A touch that tapped or dragged in the field leaves the
                // handles of what it placed: the caret's or the selection's.
                if drag.touch && placed {
                    calls.run(|| {
                        let mut failure = FirstPanic::new();
                        handles.show_for_touch(false, &mut failure);
                        failure.resume();
                    });
                }
                calls.resume();
            }
        };
        let cancel = {
            let presses = Rc::clone(&presses);
            let handles = Rc::clone(&self.touch_handles);
            let drag_anchor = Rc::clone(&drag_anchor);
            move |_: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
                let contact = PointerEventExt::pointer_id(dispatch.global);
                if presses
                    .get()
                    .is_some_and(|run| contact == Some(run.pointer.id))
                {
                    presses.set(None);
                }
                let Some(drag) = drag_anchor
                    .get()
                    .filter(|drag| contact == Some(drag.contact))
                else {
                    return;
                };
                drag_anchor.set(None);
                if matches!(drag.motion, ContactMotion::DragsWord { held_at: None, .. }) {
                    let mut calls = OwnerCalls::new();
                    end_press(&handles, &mut calls);
                    calls.resume();
                }
            }
        };

        field
            .on_pointer_down(down)
            .on_pointer_move(moved)
            .on_pointer_up(release)
            .on_pointer_cancel(cancel)
    }

    /// Wrap `child` (the pointer-handled field this method's caller just
    /// built) in a [`crate::interaction::GestureDetector`] that extends the
    /// selection to the enclosing word on double-tap.
    ///
    /// `GestureDetector` sits OUTSIDE [`crate::interaction::Listener`], not
    /// the other way round: `Listener` acts before the gesture arena decides
    /// (its own doc explains why), so it places the caret on every
    /// tap, the second one of a double tap included, whatever competes
    /// for that contact. `GestureDetector`'s
    /// `DoubleTapGestureRecognizer` independently watches the SAME pointer
    /// stream and, once it confirms two taps, widens that already-placed
    /// caret into a word selection. Reimplementing double-tap timing/slop
    /// detection by hand inside `Listener`'s handlers instead of composing
    /// the real recognizer would duplicate
    /// `flui_interaction::gesture::DoubleTapGestureRecognizer` rather than reuse
    /// it; see this crate's `ARCHITECTURE.md`, "`GestureDetector` composes AROUND
    /// `Listener`, not inside it, for double-tap word selection", for this
    /// composition.
    ///
    /// `on_double_tap_down`, not `on_double_tap`: the word selection should
    /// land as soon as the second tap is confirmed, the same instant
    /// `Listener`'s own `down` handler already placed the caret there —
    /// waiting for the second contact to also lift (`on_double_tap`) would
    /// put the caret and the word-select visibly out of sync for the
    /// gesture's duration.
    ///
    /// `drag_anchor` (the SAME cell `install_pointer_handlers` writes) is changed
    /// here once the word is selected. `Listener`'s own `down` handler already
    /// ran for this same contact and recorded where it placed the caret, and
    /// the next `move` would select from there by character, losing the word.
    /// It goes on by word instead. A touch goes on as the long press of a word does, under
    /// the magnifier, once it has left the reach of a tap.
    pub(super) fn wrap_double_tap_word_select(
        &self,
        child: impl IntoView,
        view: &EditableText,
        gestures: bool,
        drag_anchor: Rc<Cell<Option<SelectionDrag>>>,
    ) -> BoxedView {
        let obscuring = view.obscure_text.then_some(view.obscuring_character);
        let owner = self.pipeline_owner.clone();
        let anchor = self.inner_anchor.clone();
        let controller = Rc::clone(&self.controller);
        let handles = Rc::clone(&self.touch_handles);

        let mut detector =
            crate::interaction::GestureDetector::new().behavior(HitTestBehavior::Opaque);
        // A press that a widget at a placeholder takes is that widget's: a chip's button hears its
        // tap when the press ends, not once a second tap can no longer come.
        let placeholders = self.placeholder_press();
        detector = detector.admission(crate::interaction::ContactAdmission::new(move |down| {
            placeholders.is_the_fields(down)
        }));
        // Attach the callback ONLY while enabled, rather than always
        // attaching it and returning early inside — `on_double_tap_down`
        // being set at all is what makes `RecognizerGroup::double_tap_active`
        // join the arena for a contact (see its own doc). A disabled field
        // is documented to ignore pointer input entirely; leaving the
        // callback attached would still hold the shared arena across the
        // double-tap window for every tap on a disabled field, delaying an
        // ancestor's own tap and letting this no-op recognizer compete to
        // win a contact it does nothing with. `gestures` is `enabled` less a
        // field whose selection gestures the platform owns.
        if gestures {
            let presses = Rc::clone(&self.presses);
            detector = detector.on_double_tap_down(move |_ctx, details| {
                let Some(owner) = owner.as_ref() else {
                    return;
                };
                let Some(pressed) = surface_point_in_root(owner, &anchor, details.global_position)
                else {
                    return;
                };
                let obscured_text = obscuring.map(|_| controller.borrow().value());
                let Some(range) = source_word_range_at_global(
                    owner,
                    &anchor,
                    pressed,
                    obscured_text.as_ref().map(|value| value.as_str()),
                ) else {
                    return;
                };
                // A second finger's double tap leaves the first one's drag alone: the field's
                // contact is the one whose press it recorded last.
                let run = presses.get();
                let drag = drag_anchor.get();
                let own = drag.is_none_or(|drag| {
                    run.is_some_and(|run| {
                        run.pointer.id == drag.contact && run.position == details.global_position
                    })
                });
                if !own {
                    return;
                }
                // A press the field counted itself, the third and on, selects by its count, and
                // one with Shift has extended the selection.
                if run.is_some_and(|run| run.count > 1 || run.extends) {
                    return;
                }
                presses.set(run.map(|run| PressRun { count: 2, ..run }));
                // The contact goes on by word from here, a touch once it leaves a tap's reach.
                let word = (range.start, range.end);
                drag_anchor.set(drag.map(|drag| SelectionDrag {
                    unit: PressUnit::Word,
                    motion: if drag.touch {
                        ContactMotion::DragsWord {
                            word,
                            held_at: Some(details.global_position),
                        }
                    } else {
                        ContactMotion::Selects {
                            anchor: word,
                            held_at: None,
                        }
                    },
                    ..drag
                }));
                let ctrl = controller.borrow().clone();
                let mut failure = FirstPanic::new();
                failure.contain(|| ctrl.set_selection(range.start, range.end));
                if details.kind == flui_platform::input::pointer::PointerKind::Touch {
                    handles.show_for_touch(false, &mut failure);
                }
                failure.resume();
            });
        }
        // A tap the arena gives the field (not a drag, a scroll or a press on
        // something drawn over it) asks for the soft keyboard while the field
        // holds the input.
        if gestures && self.ime_handle.is_some() {
            let keyboard = KeyboardRequest {
                handle: self.ime_handle.clone(),
                token: Rc::clone(&self.ime_token),
            };
            detector = detector.on_tap_up(move |_ctx, _details| keyboard.run());
        }
        // The popup opens on the secondary tap a press in the field began,
        // through the arena (see `menu::with_secondary_tap`).
        if gestures && self.touch_handles.menu().look().is_some() {
            let field = (Rc::clone(&self.controller), Rc::clone(&self.focus_node));
            let menu = Rc::clone(self.touch_handles.menu());
            detector =
                super::menu::with_secondary_tap(detector, menu, field, self.composition_commit());
        }
        detector.child(child).boxed()
    }
}

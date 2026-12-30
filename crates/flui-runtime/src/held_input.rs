//! Bounded pointer input retained while a presentation has no committed tree.

use std::cell::RefCell;
use std::collections::VecDeque;

use flui_foundation::PresentationId;
use flui_interaction::{
    binding::SignalSource,
    events::{PointerEvent, PointerEventExt, PointerSource},
    ids::{InputSurface, PointerId},
};

use flui_platform::input::pointer::{ScrollEvent, ScrollPhase};
use smallvec::SmallVec;

use crate::input_tap::HeldInputRow;

/// Most pointer events one presentation retains while it has no committed
/// tree, counting events handed out for an in-flight replay.
pub(crate) const HELD_POINTER_CAPACITY: usize = 256;

/// One held pointer event and the surface of the window it addressed: the
/// window itself, a surface embedded in it or a popup of it, where it is dispatched once
/// the tree is committed.
///
/// While a recording runs it also holds the event's input row, which
/// dispatching it admits with the sequence the dispatch placed it in and
/// dropping it admits as never delivered (ADR-0215 §1).
#[derive(Debug)]
pub(crate) struct HeldEvent {
    /// The surface of the window the event addressed.
    pub surface: InputSurface,
    /// The event.
    pub event: PointerEvent,
    row: Option<HeldInputRow>,
    /// How far the window's input journal had come before the event.
    journalled_before: u64,
}

impl HeldEvent {
    /// Take the event's input row, to admit once the event is dispatched.
    pub(crate) fn take_row(&mut self) -> Option<HeldInputRow> {
        self.row.take()
    }
}

/// The queue reasons about pointer epochs, which the event alone decides.
impl std::ops::Deref for HeldEvent {
    type Target = PointerEvent;

    fn deref(&self) -> &PointerEvent {
        &self.event
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MotionClass {
    Contact,
    Hover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplaySupersession {
    DispatchedOpen(PointerId),
    FinalUndispatched(PointerId),
}

impl ReplaySupersession {
    fn pointer_id(self) -> PointerId {
        match self {
            Self::DispatchedOpen(pointer_id) | Self::FinalUndispatched(pointer_id) => pointer_id,
        }
    }
}

/// Pointers whose contact sequence a replay holds open, in the order their
/// Downs opened them, each with the surface that Down addressed. A pointer
/// appears once: the queue keeps one open sequence per pointer.
#[derive(Debug, Default)]
struct OpenPointers(Vec<(PointerId, InputSurface)>);

impl OpenPointers {
    fn contains(&self, pointer_id: PointerId) -> bool {
        self.0.iter().any(|(open, _)| *open == pointer_id)
    }

    /// Open `pointer_id`'s sequence on `surface`; a pointer already open
    /// keeps its place and takes the newer Down's surface.
    fn open(&mut self, pointer_id: PointerId, surface: InputSurface) {
        match self.0.iter_mut().find(|(open, _)| *open == pointer_id) {
            Some(entry) => entry.1 = surface,
            None => self.0.push((pointer_id, surface)),
        }
    }

    fn close(&mut self, pointer_id: PointerId) {
        self.0.retain(|(open, _)| *open != pointer_id);
    }

    fn close_surface(&mut self, surface: InputSurface) {
        self.0.retain(|(_, on)| *on != surface);
    }

    fn retain(&mut self, mut keep: impl FnMut(PointerId) -> bool) {
        self.0.retain(|(open, _)| keep(*open));
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    fn pointers(&self) -> impl Iterator<Item = PointerId> + '_ {
        self.0.iter().map(|(open, _)| *open)
    }
}

#[derive(Debug, Default)]
struct QueueCounters {
    coalesced_events: usize,
    dropped_events: usize,
    dropped_sequences: usize,
}

/// Whether `scroll` begins a sequence, so that nothing before it says who takes it.
pub(crate) fn begins_scroll(scroll: &ScrollEvent) -> bool {
    matches!(
        scroll.phase,
        Some(ScrollPhase::Began | ScrollPhase::MomentumBegan)
    )
}

/// Whether `scroll` ends its sequence: what follows it is taken where it is.
fn ends_scroll(scroll: &ScrollEvent) -> bool {
    matches!(
        scroll.phase,
        Some(ScrollPhase::Ended | ScrollPhase::Cancelled | ScrollPhase::MomentumEnded)
    )
}

/// Presentation-local pointer events waiting for a committed render tree.
///
/// Appends are amortized O(1). Coalescing, supersession, and safe eviction
/// are O(n) average and O(n²) worst-case; `n` is always bounded by
/// [`HELD_POINTER_CAPACITY`], so neither work nor storage can grow with an
/// uncommitted-frame storm.
pub(crate) struct HeldPointerQueue {
    presentation_id: PresentationId,
    events: VecDeque<HeldEvent>,
    replay_in_flight: bool,
    replay_reserved: usize,
    replay_tail_open_pointers: OpenPointers,
    replay_dispatched_open_pointers: OpenPointers,
    replay_supersessions: Vec<ReplaySupersession>,
    active_route_terminal_pointers: Vec<PointerId>,
    replay_active_route_terminal_pointers: Vec<PointerId>,
    replay_discard_remaining: bool,
    /// Surfaces whose events an in-flight replay discards before it exposes
    /// another: each was released or rebound while the batch was detached.
    /// Holds each surface once, so it is bounded by the surfaces that exist.
    replay_dropped_surfaces: Vec<InputSurface>,
    saturation_warned: bool,
    saturation_episodes: usize,
    counters: QueueCounters,
}

impl std::fmt::Debug for HeldPointerQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldPointerQueue")
            .field("presentation_id", &self.presentation_id)
            .field("held", &self.total_len())
            .field("replay_in_flight", &self.replay_in_flight)
            .finish_non_exhaustive()
    }
}

impl HeldPointerQueue {
    /// An empty queue for the presentation `presentation_id`, which names it
    /// in traces.
    #[must_use]
    pub fn new(presentation_id: PresentationId) -> Self {
        Self {
            presentation_id,
            events: VecDeque::new(),
            replay_in_flight: false,
            replay_reserved: 0,
            replay_tail_open_pointers: OpenPointers::default(),
            replay_dispatched_open_pointers: OpenPointers::default(),
            replay_supersessions: Vec::new(),
            active_route_terminal_pointers: Vec::new(),
            replay_active_route_terminal_pointers: Vec::new(),
            replay_discard_remaining: false,
            replay_dropped_surfaces: Vec::new(),
            saturation_warned: false,
            saturation_episodes: 0,
            counters: QueueCounters::default(),
        }
    }

    /// Admit one event without ever exposing more than the fixed capacity.
    #[cfg(test)]
    pub fn append(&mut self, event: PointerEvent) {
        self.append_with_active_contact(event, false);
    }

    /// Admit one event for the window's own surface whose pointer may
    /// already have a live gesture route.
    #[cfg(test)]
    pub fn append_with_active_contact(
        &mut self,
        event: PointerEvent,
        has_active_contact_sequence: bool,
    ) {
        self.append_on(InputSurface::Window, event, has_active_contact_sequence);
    }

    /// Admit one event for `surface` of the window whose pointer may already
    /// have a live gesture route. A move coalesces only with a move of the
    /// same pointer on the same surface.
    #[cfg(test)]
    pub fn append_on(
        &mut self,
        surface: InputSurface,
        event: PointerEvent,
        has_active_contact_sequence: bool,
    ) {
        self.append_recorded(surface, event, has_active_contact_sequence, None, 0);
    }

    /// The scrolls from `source` over the window itself that wait and are still under way: from the
    /// last one that began a sequence on, and none before one that ended it or a cancel of the
    /// source. The next packet goes on with them once they are dispatched.
    pub(crate) fn waiting_scrolls(&self, source: SignalSource) -> SmallVec<[PointerEvent; 4]> {
        let mut waiting = SmallVec::new();
        for held in &self.events {
            match &held.event {
                PointerEvent::Cancel(cancel) if SignalSource::from(cancel.pointer) == source => {
                    waiting.clear();
                }
                PointerEvent::Scroll(scroll)
                    if held.surface == InputSurface::Window
                        && SignalSource::from(scroll.pointer) == source =>
                {
                    if begins_scroll(scroll) || ends_scroll(scroll) {
                        waiting.clear();
                    }
                    if !ends_scroll(scroll) {
                        waiting.push(held.event.clone());
                    }
                }
                _ => {}
            }
        }
        waiting
    }

    /// How far the window's input journal had come before the first event that
    /// still waits; `None` while none does. What the journal holds past that
    /// has not all been dispatched.
    pub(crate) fn journalled_before(&self) -> Option<u64> {
        let before = |held: &HeldEvent| held.journalled_before;
        // A coalesced move keeps the place of its first packet in the journal,
        // and stands in the queue where its last one came.
        self.events.iter().map(before).min()
    }

    /// Admit one event for `surface` of the window whose pointer may already
    /// have a live gesture route, with the event's input row while a
    /// recording runs: the row is admitted when the event is dispatched, or
    /// as undelivered when the queue refuses or discards it. A move coalesces
    /// only with a move of the same pointer on the same surface.
    ///
    /// `journalled_before` is how far the window's input journal had come
    /// before the event ([`Self::journalled_before`]).
    pub(crate) fn append_recorded(
        &mut self,
        surface: InputSurface,
        event: PointerEvent,
        has_active_contact_sequence: bool,
        row: Option<HeldInputRow>,
        journalled_before: u64,
    ) {
        let mut held = HeldEvent {
            surface,
            event,
            row,
            journalled_before,
        };
        let pointer_id = held.event.pointer_id();
        let motion_class = Self::motion_class(&held.event);
        let has_queued_open_epoch = pointer_id.is_some_and(|id| self.has_open_epoch(id));
        let has_active_route_open = has_active_contact_sequence
            && pointer_id.is_some_and(|id| !self.has_active_route_terminal_after_latest_down(id));
        let has_open_epoch = has_queued_open_epoch || has_active_route_open;

        if matches!(motion_class, Some(MotionClass::Contact)) && !has_open_epoch {
            self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
            return;
        }
        if matches!(
            held.event,
            PointerEvent::ButtonChange(_) | PointerEvent::Up(_) | PointerEvent::Cancel(_)
        ) && !has_open_epoch
        {
            self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
            return;
        }

        if let Some(pointer_id) = pointer_id
            && matches!(held.event, PointerEvent::Down(_))
        {
            let replay_supersession =
                if self.replay_in_flight && self.replay_tail_open_pointers.contains(pointer_id) {
                    Some(ReplaySupersession::FinalUndispatched(pointer_id))
                } else if self.replay_in_flight
                    && self.replay_dispatched_open_pointers.contains(pointer_id)
                {
                    Some(ReplaySupersession::DispatchedOpen(pointer_id))
                } else {
                    None
                };
            if replay_supersession.is_some() || self.has_open_epoch(pointer_id) {
                self.remove_open_epoch(pointer_id);
                if let Some(replay_supersession) = replay_supersession
                    && !self
                        .replay_supersessions
                        .iter()
                        .any(|queued| queued.pointer_id() == pointer_id)
                {
                    self.replay_supersessions.push(replay_supersession);
                }
            }
        }

        if let Some(pointer_id) = pointer_id
            && let Some(class) = motion_class
            && let Some(index) = self.coalescible_motion_index(pointer_id, class)
            && self.events[index].surface == held.surface
            && let PointerEvent::Move(newer) = &mut held.event
            && let PointerEvent::Move(older) = &mut self.events[index].event
            && newer.try_coalesce_from(older).is_ok()
        {
            // The older packet retires here, its history kept by the newer one.
            if let Some(older) = self.events.remove(index) {
                held.journalled_before = older.journalled_before;
            }
            self.events.push_back(held);
            self.counters.coalesced_events = self.counters.coalesced_events.saturating_add(1);
            return;
        }

        let is_terminal = matches!(held.event, PointerEvent::Up(_) | PointerEvent::Cancel(_));
        let needs_active_terminal_room = is_terminal && has_active_route_open;
        let has_room = if let Some(pointer_id) = pointer_id
            && needs_active_terminal_room
        {
            self.make_room_for_active_route_terminal(pointer_id)
        } else if is_terminal {
            true
        } else {
            self.make_room_for_one()
        };
        if !has_room {
            self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
            self.note_saturation(
                self.total_len()
                    .saturating_add(1)
                    .saturating_sub(HELD_POINTER_CAPACITY),
            );
            return;
        }

        self.events.push_back(held);
        if let Some(pointer_id) = pointer_id
            && is_terminal
            && has_active_route_open
        {
            self.record_active_route_terminal(pointer_id);
        }
        while self.total_len() > HELD_POINTER_CAPACITY {
            let over_capacity = self.total_len().saturating_sub(HELD_POINTER_CAPACITY);
            let removed = self.evict_oldest_complete_sequence();
            debug_assert!(
                removed,
                "a terminal admitted above capacity completes an evictable pointer epoch"
            );
            if !removed {
                let _ = self.events.pop_back();
                self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
                break;
            }
            self.note_saturation(over_capacity);
        }
        debug_assert!(self.total_len() <= HELD_POINTER_CAPACITY);
    }

    /// The pointer left the window: remove the hover motion it leaves behind there, and on what lies
    /// in the window. A popup's stays, since its surface reports a leave of its own, and so does
    /// every contact.
    pub fn drop_window_hovers(&mut self) {
        let before = self.events.len();
        self.events.retain(|held| {
            Self::motion_class(held) != Some(MotionClass::Hover)
                || !held.surface.is_left_with_window()
        });
        let dropped = before.saturating_sub(self.events.len());
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(dropped);
        if dropped != 0 {
            self.trace_counts("dropped held pointer hovers", dropped);
        }
        debug_assert!(self.total_len() <= HELD_POINTER_CAPACITY);
    }

    /// Drop every held contact sequence that is still open: a Down with no
    /// Up or Cancel after it, together with everything its pointer queued
    /// since. Complete sequences, hover and other pointers' input stay.
    ///
    /// Called when the presentation's pointer sequences are cancelled (focus
    /// loss, hidden, paused). An open epoch's terminal is no longer coming
    /// to this window, so replaying its Down at the next commit would open a
    /// route nothing closes. Its Down never reached a widget, so dropping it
    /// delivers nothing rather than a Down and Cancel pair for a gesture the
    /// user already abandoned. During a replay, an epoch the batch began is
    /// discarded from the batch the same way a superseding Down discards it.
    pub fn drop_open_sequences(&mut self) {
        let mut candidates: Vec<PointerId> = Vec::new();
        let queued_downs = self
            .events
            .iter()
            .filter(|event| matches!(event.event, PointerEvent::Down(_)))
            .filter_map(|held| held.event.pointer_id());
        for pointer_id in self
            .replay_tail_open_pointers
            .pointers()
            .chain(self.replay_dispatched_open_pointers.pointers())
            .chain(queued_downs)
        {
            if !candidates.contains(&pointer_id) {
                candidates.push(pointer_id);
            }
        }
        let mut dropped = 0usize;
        let mut sequences = 0usize;
        for pointer_id in candidates {
            if !self.has_open_epoch(pointer_id) {
                continue;
            }
            let queued_start = self.events.iter().rposition(|event| {
                matches!(event.event, PointerEvent::Down(_))
                    && event.pointer_id() == Some(pointer_id)
            });
            let start = queued_start.unwrap_or(0);
            let before = self.events.len();
            self.events = std::mem::take(&mut self.events)
                .into_iter()
                .enumerate()
                .filter_map(|(index, event)| {
                    let belongs_to_open_epoch =
                        index >= start && event.pointer_id() == Some(pointer_id);
                    (!belongs_to_open_epoch).then_some(event)
                })
                .collect();
            dropped = dropped.saturating_add(before.saturating_sub(self.events.len()));
            sequences = sequences.saturating_add(1);
            // An epoch that began inside the detached batch is discarded
            // from it before the replay exposes another event.
            if self.replay_in_flight && queued_start.is_none() {
                let supersession = if self.replay_tail_open_pointers.contains(pointer_id) {
                    ReplaySupersession::FinalUndispatched(pointer_id)
                } else {
                    ReplaySupersession::DispatchedOpen(pointer_id)
                };
                if !self
                    .replay_supersessions
                    .iter()
                    .any(|queued| queued.pointer_id() == pointer_id)
                {
                    self.replay_supersessions.push(supersession);
                }
            }
            // The epoch is closed from here on: contact input arriving for
            // it before the next Down is refused at admission.
            self.replay_tail_open_pointers.close(pointer_id);
            self.replay_dispatched_open_pointers.close(pointer_id);
        }
        self.retain_recorded_active_route_terminals();
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(dropped);
        self.counters.dropped_sequences = self.counters.dropped_sequences.saturating_add(sequences);
        if sequences != 0 {
            self.trace_counts("dropped open held pointer sequences", sequences);
        }
    }

    /// Drop every held event `surface` reported, open sequences and complete
    /// ones alike: the surface stopped showing the subtree whose coordinates
    /// they are in. A replay in flight discards the surface's events it has
    /// not yet dispatched before it exposes another, and the sequences its
    /// Downs on the surface opened close, so their contact input is refused
    /// until a fresh Down. Other surfaces' input stays.
    pub fn drop_surface(&mut self, surface: InputSurface) {
        let before = self.events.len();
        self.events.retain(|held| held.surface != surface);
        let dropped = before.saturating_sub(self.events.len());
        // As in `drop_open_sequences`, a closed sequence admits no tail.
        self.replay_tail_open_pointers.close_surface(surface);
        self.replay_dispatched_open_pointers.close_surface(surface);
        self.retain_recorded_active_route_terminals();
        if self.replay_in_flight && !self.replay_dropped_surfaces.contains(&surface) {
            self.replay_dropped_surfaces.push(surface);
        }
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(dropped);
        if dropped != 0 {
            self.trace_counts("dropped a surface's held pointer input", dropped);
        }
    }

    /// Events held, counting those handed out for an in-flight replay.
    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.total_len()
    }

    /// Whether no event is held, counting those handed out for an in-flight
    /// replay.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total_len() == 0
    }

    /// Drop every held event. A replay in flight discards what it has not
    /// yet dispatched.
    pub fn clear(&mut self) {
        let dropped = self.total_len();
        self.events.clear();
        self.replay_reserved = 0;
        self.replay_tail_open_pointers.clear();
        self.replay_dispatched_open_pointers.clear();
        self.replay_supersessions.clear();
        self.active_route_terminal_pointers.clear();
        self.replay_active_route_terminal_pointers.clear();
        self.replay_discard_remaining = self.replay_in_flight;
        self.replay_dropped_surfaces.clear();
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(dropped);
        if dropped != 0 {
            self.trace_counts("dropped held pointer input", dropped);
        }
    }

    /// Drop every held event that aims at the picture the presentation no
    /// longer follows, and answer the contacts among them still down. What says
    /// that a pointer is gone (it left, or its device did) aims at nothing and
    /// stays, for what it hovered to hear of it.
    pub(crate) fn drop_aimed(&mut self) -> SmallVec<[PointerSource; 2]> {
        let mut down: SmallVec<[PointerSource; 2]> = SmallVec::new();
        let mut gone = VecDeque::new();
        for held in std::mem::take(&mut self.events) {
            match &held.event {
                PointerEvent::Down(press) => down.push(press.pointer),
                PointerEvent::Up(release) => down.retain(|open| open.id != release.pointer.id),
                PointerEvent::Cancel(cancel) => down.retain(|open| open.id != cancel.pointer.id),
                PointerEvent::Leave(_) | PointerEvent::DeviceRemoved(_) => gone.push_back(held),
                _ => {}
            }
        }
        self.clear();
        self.events = gone;
        down
    }

    fn total_len(&self) -> usize {
        self.events.len().saturating_add(self.replay_reserved)
    }

    fn motion_class(event: &PointerEvent) -> Option<MotionClass> {
        match event {
            PointerEvent::Move(update) if update.buttons.is_empty() => Some(MotionClass::Hover),
            PointerEvent::Move(_) => Some(MotionClass::Contact),
            _ => None,
        }
    }

    fn has_open_epoch(&self, pointer_id: PointerId) -> bool {
        let mut is_open = self.replay_tail_open_pointers.contains(pointer_id)
            || self.replay_dispatched_open_pointers.contains(pointer_id);
        for event in &self.events {
            if event.pointer_id() != Some(pointer_id) {
                continue;
            }
            match &event.event {
                PointerEvent::Down(_) => is_open = true,
                PointerEvent::Up(_) | PointerEvent::Cancel(_) => is_open = false,
                _ => {}
            }
        }
        is_open
    }

    fn coalescible_motion_index(&self, pointer_id: PointerId, class: MotionClass) -> Option<usize> {
        let index = self
            .events
            .iter()
            .rposition(|queued| queued.pointer_id() == Some(pointer_id))?;
        if Self::motion_class(&self.events[index]) != Some(class) {
            return None;
        }
        Some(index)
    }

    fn remove_open_epoch(&mut self, pointer_id: PointerId) {
        let mut open_start = None;
        for (index, event) in self.events.iter().enumerate() {
            if event.pointer_id() != Some(pointer_id) {
                continue;
            }
            match &event.event {
                PointerEvent::Down(_) => open_start = Some(index),
                PointerEvent::Up(_) | PointerEvent::Cancel(_) => open_start = None,
                _ => {}
            }
        }
        let Some(open_start) = open_start else {
            return;
        };
        let before = self.events.len();
        self.events = std::mem::take(&mut self.events)
            .into_iter()
            .enumerate()
            .filter_map(|(index, event)| {
                let belongs_to_superseded_epoch =
                    index >= open_start && event.pointer_id() == Some(pointer_id);
                (!belongs_to_superseded_epoch).then_some(event)
            })
            .collect();
        let removed = before.saturating_sub(self.events.len());
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(removed);
        self.counters.dropped_sequences = self.counters.dropped_sequences.saturating_add(1);
        self.retain_recorded_active_route_terminals();
    }

    fn make_room_for_one(&mut self) -> bool {
        while self.total_len() >= HELD_POINTER_CAPACITY {
            if !self.evict_oldest_complete_sequence() {
                return false;
            }
            self.note_saturation(1);
        }
        true
    }

    fn make_room_for_active_route_terminal(&mut self, pointer_id: PointerId) -> bool {
        while self.total_len() >= HELD_POINTER_CAPACITY {
            let evicted = self.evict_oldest_complete_sequence()
                || self.evict_oldest_hover()
                || self.evict_oldest_contact_motion(pointer_id)
                || self.evict_oldest_discrete()
                || self.evict_oldest_incomplete_sequence();
            if !evicted {
                return false;
            }
            self.note_saturation(1);
        }
        true
    }

    fn evict_oldest_complete_sequence(&mut self) -> bool {
        let mut victim = None;
        for (start, event) in self.events.iter().enumerate() {
            if !matches!(event.event, PointerEvent::Down(_)) {
                continue;
            }
            let Some(pointer_id) = event.pointer_id() else {
                continue;
            };
            for (end, candidate) in self.events.iter().enumerate().skip(start + 1) {
                if candidate.pointer_id() != Some(pointer_id) {
                    continue;
                }
                match &candidate.event {
                    PointerEvent::Down(_) => break,
                    PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                        if self.must_keep_protected_terminal_at(pointer_id, end) {
                            break;
                        }
                        victim = Some((pointer_id, start, end));
                        break;
                    }
                    _ => {}
                }
            }
            if victim.is_some() {
                break;
            }
        }
        let Some((pointer_id, start, end)) = victim else {
            return false;
        };
        let before = self.events.len();
        self.events = std::mem::take(&mut self.events)
            .into_iter()
            .enumerate()
            .filter_map(|(index, event)| {
                let belongs_to_victim =
                    (start..=end).contains(&index) && event.pointer_id() == Some(pointer_id);
                (!belongs_to_victim).then_some(event)
            })
            .collect();
        let removed = before.saturating_sub(self.events.len());
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(removed);
        self.counters.dropped_sequences = self.counters.dropped_sequences.saturating_add(1);
        self.retain_recorded_active_route_terminals();
        true
    }

    fn evict_oldest_discrete(&mut self) -> bool {
        let Some(index) = self.events.iter().position(|event| {
            !matches!(
                event.event,
                PointerEvent::Down(_)
                    | PointerEvent::ButtonChange(_)
                    | PointerEvent::Move(_)
                    | PointerEvent::Up(_)
                    | PointerEvent::Cancel(_)
            )
        }) else {
            return false;
        };
        let _ = self.events.remove(index);
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
        true
    }

    fn evict_oldest_hover(&mut self) -> bool {
        let Some(index) = self
            .events
            .iter()
            .position(|event| Self::motion_class(event) == Some(MotionClass::Hover))
        else {
            return false;
        };
        let _ = self.events.remove(index);
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
        true
    }

    fn evict_oldest_contact_motion(&mut self, pointer_id: PointerId) -> bool {
        let Some(index) = self.events.iter().position(|event| {
            event.pointer_id() == Some(pointer_id)
                && Self::motion_class(event) == Some(MotionClass::Contact)
        }) else {
            return false;
        };
        let _ = self.events.remove(index);
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
        true
    }

    fn protected_terminal_count(&self, pointer_id: PointerId) -> usize {
        self.active_route_terminal_pointers
            .iter()
            .filter(|protected| **protected == pointer_id)
            .count()
    }

    fn is_protected_terminal_at(&self, pointer_id: PointerId, terminal_index: usize) -> bool {
        let protected_terminal_count = self.protected_terminal_count(pointer_id);
        let total_terminal_count = self
            .events
            .iter()
            .filter(|event| {
                event.pointer_id() == Some(pointer_id)
                    && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
            })
            .count();
        let mut terminal_count = 0usize;
        for (index, event) in self.events.iter().enumerate() {
            if event.pointer_id() == Some(pointer_id)
                && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
            {
                terminal_count = terminal_count.saturating_add(1);
            }
            if index == terminal_index {
                return total_terminal_count.saturating_sub(terminal_count)
                    < protected_terminal_count;
            }
        }
        false
    }

    fn must_keep_protected_terminal_at(
        &self,
        pointer_id: PointerId,
        terminal_index: usize,
    ) -> bool {
        if !self.is_protected_terminal_at(pointer_id, terminal_index) {
            return false;
        }
        self.protected_terminal_suffix_count(pointer_id, terminal_index) == 1
    }

    fn protected_terminal_suffix_count(
        &self,
        pointer_id: PointerId,
        terminal_index: usize,
    ) -> usize {
        let protected_terminal_count = self.protected_terminal_count(pointer_id);
        let total_terminal_count = self
            .events
            .iter()
            .filter(|event| {
                event.pointer_id() == Some(pointer_id)
                    && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
            })
            .count();
        let mut terminal_count = 0usize;
        let mut protected_suffix_count = 0usize;
        for (index, event) in self.events.iter().enumerate() {
            if event.pointer_id() == Some(pointer_id)
                && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
            {
                terminal_count = terminal_count.saturating_add(1);
                if index >= terminal_index
                    && total_terminal_count.saturating_sub(terminal_count)
                        < protected_terminal_count
                {
                    protected_suffix_count = protected_suffix_count.saturating_add(1);
                }
            }
        }
        protected_suffix_count
    }

    fn has_active_route_terminal_after_latest_down(&self, pointer_id: PointerId) -> bool {
        let protected_terminal_count = self.protected_terminal_count(pointer_id);
        let total_terminal_count = self
            .events
            .iter()
            .filter(|event| {
                event.pointer_id() == Some(pointer_id)
                    && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
            })
            .count();
        let mut terminal_count = 0usize;
        let mut has_protected_terminal_after_latest_down = self
            .replay_active_route_terminal_pointers
            .contains(&pointer_id);
        for event in &self.events {
            if event.pointer_id() != Some(pointer_id) {
                continue;
            }
            match &event.event {
                PointerEvent::Down(_) => has_protected_terminal_after_latest_down = false,
                PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                    terminal_count = terminal_count.saturating_add(1);
                    has_protected_terminal_after_latest_down = total_terminal_count
                        .saturating_sub(terminal_count)
                        < protected_terminal_count;
                }
                _ => {}
            }
        }
        has_protected_terminal_after_latest_down
    }

    fn record_active_route_terminal(&mut self, pointer_id: PointerId) {
        self.active_route_terminal_pointers.push(pointer_id);
    }

    fn retain_recorded_active_route_terminals(&mut self) {
        let mut retained_pointers = Vec::new();
        for pointer_id in &self.active_route_terminal_pointers {
            let retained_count = retained_pointers
                .iter()
                .filter(|retained| *retained == pointer_id)
                .count();
            let terminal_count = self
                .events
                .iter()
                .filter(|event| {
                    event.pointer_id() == Some(*pointer_id)
                        && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
                })
                .count();
            if retained_count < terminal_count {
                retained_pointers.push(*pointer_id);
            }
        }
        self.active_route_terminal_pointers = retained_pointers;
    }

    fn retain_replay_active_route_terminals(&mut self, replay_events: &VecDeque<HeldEvent>) {
        let mut retained_pointers = Vec::new();
        for pointer_id in &self.replay_active_route_terminal_pointers {
            let retained_count = retained_pointers
                .iter()
                .filter(|retained| *retained == pointer_id)
                .count();
            let terminal_count = replay_events
                .iter()
                .filter(|event| {
                    event.pointer_id() == Some(*pointer_id)
                        && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
                })
                .count();
            if retained_count < terminal_count {
                retained_pointers.push(*pointer_id);
            }
        }
        self.replay_active_route_terminal_pointers = retained_pointers;
    }

    fn remove_replay_active_route_terminal(
        &mut self,
        pointer_id: PointerId,
        replay_events_after_dispatch: &VecDeque<HeldEvent>,
    ) {
        let protected_terminal_count = self
            .replay_active_route_terminal_pointers
            .iter()
            .filter(|protected| **protected == pointer_id)
            .count();
        let remaining_terminal_count = replay_events_after_dispatch
            .iter()
            .filter(|event| {
                event.pointer_id() == Some(pointer_id)
                    && matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
            })
            .count();
        if remaining_terminal_count >= protected_terminal_count {
            return;
        }
        if let Some(index) = self
            .replay_active_route_terminal_pointers
            .iter()
            .position(|protected| *protected == pointer_id)
        {
            let _ = self.replay_active_route_terminal_pointers.remove(index);
        }
    }

    fn evict_oldest_incomplete_sequence(&mut self) -> bool {
        let mut open_epochs = Vec::new();
        for (index, event) in self.events.iter().enumerate() {
            let Some(pointer_id) = event.pointer_id() else {
                continue;
            };
            match &event.event {
                PointerEvent::Down(_) => {
                    open_epochs.retain(|(open_pointer, _)| *open_pointer != pointer_id);
                    open_epochs.push((pointer_id, index));
                }
                PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                    open_epochs.retain(|(open_pointer, _)| *open_pointer != pointer_id);
                }
                _ => {}
            }
        }
        let Some((pointer_id, start)) = open_epochs.into_iter().min_by_key(|(_, start)| *start)
        else {
            return false;
        };
        let before = self.events.len();
        self.events = std::mem::take(&mut self.events)
            .into_iter()
            .enumerate()
            .filter_map(|(index, event)| {
                let belongs_to_victim = index >= start && event.pointer_id() == Some(pointer_id);
                (!belongs_to_victim).then_some(event)
            })
            .collect();
        let removed = before.saturating_sub(self.events.len());
        self.counters.dropped_events = self.counters.dropped_events.saturating_add(removed);
        self.counters.dropped_sequences = self.counters.dropped_sequences.saturating_add(1);
        self.retain_recorded_active_route_terminals();
        true
    }

    fn note_saturation(&mut self, over_capacity: usize) {
        if self.saturation_warned {
            return;
        }
        self.saturation_warned = true;
        self.saturation_episodes = self.saturation_episodes.saturating_add(1);
        tracing::warn!(
            presentation_id = self.presentation_id.as_u64(),
            capacity = HELD_POINTER_CAPACITY,
            queued = self.total_len(),
            over_capacity,
            dropped_events = self.counters.dropped_events,
            dropped_sequences = self.counters.dropped_sequences,
            "held pointer input reached its defensive capacity"
        );
    }

    fn trace_counts(&self, operation: &'static str, affected: usize) {
        tracing::trace!(
            presentation_id = self.presentation_id.as_u64(),
            capacity = HELD_POINTER_CAPACITY,
            queued = self.total_len(),
            coalesced_events = self.counters.coalesced_events,
            dropped_events = self.counters.dropped_events,
            dropped_sequences = self.counters.dropped_sequences,
            remaining = self.total_len(),
            affected,
            operation,
            "held pointer queue operation"
        );
    }

    fn finish_replay(&mut self, completed: bool, restored: usize) {
        self.replay_in_flight = false;
        self.replay_reserved = 0;
        self.replay_tail_open_pointers.clear();
        self.replay_dispatched_open_pointers.clear();
        self.replay_supersessions.clear();
        self.replay_discard_remaining = false;
        self.replay_dropped_surfaces.clear();
        self.trace_counts(
            if completed {
                "drained held pointer input"
            } else {
                "restored aborted held pointer replay"
            },
            restored,
        );
        if completed {
            self.replay_active_route_terminal_pointers.clear();
            self.retain_recorded_active_route_terminals();
            self.saturation_warned = false;
            self.counters = QueueCounters::default();
        } else {
            self.active_route_terminal_pointers
                .append(&mut self.replay_active_route_terminal_pointers);
            self.retain_recorded_active_route_terminals();
        }
        debug_assert!(self.total_len() <= HELD_POINTER_CAPACITY);
    }

    fn finish_cleared_replay(&mut self, discarded: usize) {
        self.replay_in_flight = false;
        self.replay_reserved = 0;
        self.replay_tail_open_pointers.clear();
        self.replay_dispatched_open_pointers.clear();
        self.replay_supersessions.clear();
        self.active_route_terminal_pointers.clear();
        self.replay_active_route_terminal_pointers.clear();
        self.replay_discard_remaining = false;
        self.replay_dropped_surfaces.clear();
        self.trace_counts("discarded cleared held pointer replay", discarded);
        debug_assert!(self.total_len() <= HELD_POINTER_CAPACITY);
    }
}

/// Detached replay batch that restores its undispatched suffix on unwind.
///
/// No `RefMut` survives `next`, so a dispatch callback may enqueue input
/// reentrantly. Dropping an unfinished batch places its suffix ahead of that
/// newly queued input and clears the in-flight state.
#[must_use = "dropping an unconsumed replay batch restores its remaining input"]
pub(crate) struct HeldPointerReplay<'a> {
    queue: &'a RefCell<HeldPointerQueue>,
    remaining: VecDeque<HeldEvent>,
    snapshot_events: usize,
    completed: bool,
}

impl std::fmt::Debug for HeldPointerReplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldPointerReplay")
            .field("remaining", &self.remaining.len())
            .field("snapshot_events", &self.snapshot_events)
            .field("completed", &self.completed)
            .finish_non_exhaustive()
    }
}

impl<'a> HeldPointerReplay<'a> {
    /// Detach every held event into a replay batch, or `None` when a replay
    /// of this queue is already in flight.
    pub fn begin(queue: &'a RefCell<HeldPointerQueue>) -> Option<Self> {
        let remaining = {
            let mut queue = queue.borrow_mut();
            if queue.replay_in_flight {
                return None;
            }
            let remaining = std::mem::take(&mut queue.events);
            queue.replay_in_flight = true;
            queue.replay_reserved = remaining.len();
            queue.replay_active_route_terminal_pointers =
                std::mem::take(&mut queue.active_route_terminal_pointers);
            for event in &remaining {
                let Some(pointer_id) = event.pointer_id() else {
                    continue;
                };
                match &event.event {
                    PointerEvent::Down(_) => {
                        queue
                            .replay_tail_open_pointers
                            .open(pointer_id, event.surface);
                    }
                    PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                        queue.replay_tail_open_pointers.close(pointer_id);
                    }
                    _ => {}
                }
            }
            remaining
        };
        Some(Self {
            queue,
            snapshot_events: remaining.len(),
            remaining,
            completed: false,
        })
    }

    /// Finish a fully dispatched batch. A batch with events left restores
    /// them to the queue instead, as dropping it would.
    pub fn complete(mut self) {
        if self.remaining.is_empty() {
            self.complete_inner();
        }
    }

    fn complete_inner(&mut self) {
        if self.completed {
            return;
        }
        self.queue
            .borrow_mut()
            .finish_replay(true, self.snapshot_events);
        self.completed = true;
    }

    fn discard_remaining_if_cleared(&mut self) -> bool {
        if !self.queue.borrow().replay_discard_remaining {
            return false;
        }
        let discarded = self.remaining.len();
        self.remaining.clear();
        self.queue.borrow_mut().finish_cleared_replay(discarded);
        self.completed = true;
        true
    }

    /// Discard the events of the surfaces dropped while this batch was
    /// detached ([`HeldPointerQueue::drop_surface`]), before exposing another.
    fn discard_dropped_surfaces(&mut self) {
        let surfaces = std::mem::take(&mut self.queue.borrow_mut().replay_dropped_surfaces);
        if surfaces.is_empty() {
            return;
        }
        let before = self.remaining.len();
        // The discarded events, and their input rows, drop with no borrow of
        // the queue held.
        self.remaining
            .retain(|held| !surfaces.contains(&held.surface));
        let removed = before.saturating_sub(self.remaining.len());
        let mut queue = self.queue.borrow_mut();
        queue.replay_reserved = queue.replay_reserved.saturating_sub(removed);
        // A pointer with nothing left in the batch has no open tail in it.
        let remaining = &self.remaining;
        queue
            .replay_tail_open_pointers
            .retain(|open| remaining.iter().any(|held| held.pointer_id() == Some(open)));
        queue.retain_replay_active_route_terminals(remaining);
        queue.counters.dropped_events = queue.counters.dropped_events.saturating_add(removed);
    }

    /// Apply replay-time repeated-Down requests before exposing another old
    /// event. The request list and every scan are bounded by the queue cap.
    fn discard_superseded_suffixes(&mut self) {
        let supersessions = {
            let mut queue = self.queue.borrow_mut();
            std::mem::take(&mut queue.replay_supersessions)
        };
        if supersessions.is_empty() {
            return;
        }

        let mut removed_events = 0usize;
        let mut removed_sequences = 0usize;
        for supersession in supersessions {
            let pointer_id = supersession.pointer_id();
            let before = self.remaining.len();
            let clears_tail_open = match supersession {
                ReplaySupersession::DispatchedOpen(_) => {
                    let mut removing_epoch = true;
                    self.remaining = std::mem::take(&mut self.remaining)
                        .into_iter()
                        .filter_map(|event| {
                            if event.pointer_id() != Some(pointer_id) {
                                return Some(event);
                            }
                            if removing_epoch {
                                if matches!(
                                    event.event,
                                    PointerEvent::Up(_) | PointerEvent::Cancel(_)
                                ) {
                                    removing_epoch = false;
                                }
                                return None;
                            }
                            Some(event)
                        })
                        .collect();
                    removing_epoch
                }
                ReplaySupersession::FinalUndispatched(_) => {
                    let mut open_start = None;
                    for (index, event) in self.remaining.iter().enumerate() {
                        if event.pointer_id() != Some(pointer_id) {
                            continue;
                        }
                        match &event.event {
                            PointerEvent::Down(_) => open_start = Some(index),
                            PointerEvent::Up(_) | PointerEvent::Cancel(_) => open_start = None,
                            _ => {}
                        }
                    }
                    if let Some(open_start) = open_start {
                        self.remaining = std::mem::take(&mut self.remaining)
                            .into_iter()
                            .enumerate()
                            .filter_map(|(index, event)| {
                                let belongs_to_final_open_epoch =
                                    index >= open_start && event.pointer_id() == Some(pointer_id);
                                (!belongs_to_final_open_epoch).then_some(event)
                            })
                            .collect();
                    }
                    true
                }
            };
            let removed = before.saturating_sub(self.remaining.len());
            removed_events = removed_events.saturating_add(removed);
            removed_sequences = removed_sequences.saturating_add(usize::from(removed != 0));

            let mut queue = self.queue.borrow_mut();
            if matches!(supersession, ReplaySupersession::DispatchedOpen(_)) {
                queue.replay_dispatched_open_pointers.close(pointer_id);
            }
            if clears_tail_open {
                queue.replay_tail_open_pointers.close(pointer_id);
            }
        }

        let mut queue = self.queue.borrow_mut();
        queue.replay_reserved = queue.replay_reserved.saturating_sub(removed_events);
        queue.retain_replay_active_route_terminals(&self.remaining);
        queue.counters.dropped_events =
            queue.counters.dropped_events.saturating_add(removed_events);
        queue.counters.dropped_sequences = queue
            .counters
            .dropped_sequences
            .saturating_add(removed_sequences);
    }
}

/// Each held event, with the surface it addressed, in arrival order.
impl Iterator for HeldPointerReplay<'_> {
    type Item = HeldEvent;

    fn next(&mut self) -> Option<Self::Item> {
        if self.discard_remaining_if_cleared() {
            return None;
        }
        self.discard_dropped_surfaces();
        self.discard_superseded_suffixes();
        let event = self.remaining.pop_front();
        if let Some(event) = &event {
            let pointer_id = event.pointer_id();
            let final_open_down_remains = matches!(event.event, PointerEvent::Down(_))
                && self.remaining.iter().any(|remaining| {
                    matches!(remaining.event, PointerEvent::Down(_))
                        && remaining.pointer_id() == pointer_id
                });
            let mut queue = self.queue.borrow_mut();
            queue.replay_reserved = queue.replay_reserved.saturating_sub(1);
            if let Some(pointer_id) = pointer_id {
                match &event.event {
                    PointerEvent::Down(_) => {
                        if !final_open_down_remains {
                            queue.replay_tail_open_pointers.close(pointer_id);
                        }
                        queue
                            .replay_dispatched_open_pointers
                            .open(pointer_id, event.surface);
                    }
                    PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                        queue.replay_dispatched_open_pointers.close(pointer_id);
                    }
                    _ => {}
                }
                if matches!(event.event, PointerEvent::Up(_) | PointerEvent::Cancel(_)) {
                    queue.remove_replay_active_route_terminal(pointer_id, &self.remaining);
                }
            }
        } else {
            self.complete_inner();
        }
        event
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.remaining.len();
        let lower_bound = match self.queue.try_borrow() {
            Ok(queue)
                if queue.replay_supersessions.is_empty()
                    && queue.replay_dropped_surfaces.is_empty() =>
            {
                remaining
            }
            Ok(_) | Err(_) => 0,
        };
        (lower_bound, Some(remaining))
    }
}

impl Drop for HeldPointerReplay<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        if self.remaining.is_empty() {
            self.complete_inner();
            return;
        }
        if self.discard_remaining_if_cleared() {
            return;
        }
        self.discard_dropped_surfaces();
        self.discard_superseded_suffixes();
        let restored = self.remaining.len();
        let mut queue = self.queue.borrow_mut();
        let mut merged = std::mem::take(&mut self.remaining);
        merged.append(&mut queue.events);
        queue.events = merged;
        queue.finish_replay(false, restored);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use flui_foundation::PresentationId;
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::pointer::{PointerButtons, PointerKind};
    use flui_interaction::events::{
        PointerEventExt as _, make_cancel_event_for_id, make_down_event_for_id,
        make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::{
        events::PointerEvent,
        ids::{InputSurface, PointerId},
    };

    use super::{HELD_POINTER_CAPACITY, HeldPointerQueue, HeldPointerReplay};

    fn pointer(raw: u64) -> PointerId {
        PointerId::try_from(raw).expect("test pointer ids are nonzero")
    }

    fn position(x: f64) -> Offset<f64> {
        Offset::new(x, 0.0)
    }

    fn down(pointer_id: PointerId) -> PointerEvent {
        make_down_event_for_id(pointer_id, position(0.0), PointerKind::Touch)
            .expect("test pointer positions are finite")
    }

    fn contact_move(pointer_id: PointerId, x: f64) -> PointerEvent {
        make_move_event_for_id(pointer_id, position(x), PointerKind::Touch)
            .expect("test pointer positions are finite")
    }

    fn hover(pointer_id: PointerId, x: f64) -> PointerEvent {
        let mut event = make_move_event_for_id(pointer_id, position(x), PointerKind::Mouse)
            .expect("test pointer positions are finite");
        let PointerEvent::Move(update) = &mut event else {
            unreachable!("the move helper always constructs PointerEvent::Move")
        };
        update.buttons = PointerButtons::NONE;
        event
    }

    fn up(pointer_id: PointerId) -> PointerEvent {
        make_up_event_for_id(pointer_id, position(9.0), PointerKind::Touch)
            .expect("test pointer positions are finite")
    }

    fn cancel(pointer_id: PointerId) -> PointerEvent {
        make_cancel_event_for_id(pointer_id, PointerKind::Touch)
    }

    fn positions(events: &[PointerEvent]) -> Vec<f64> {
        events
            .iter()
            .map(|event| event.position().expect("test events carry positions").dx)
            .collect()
    }

    fn drain(queue: &RefCell<HeldPointerQueue>) -> Vec<PointerEvent> {
        let mut replay = HeldPointerReplay::begin(queue).expect("no replay is already in flight");
        let events = replay.by_ref().map(|held| held.event).collect();
        replay.complete();
        events
    }

    fn open_pointers(open: &super::OpenPointers) -> Vec<PointerId> {
        open.pointers().collect()
    }

    fn queue() -> RefCell<HeldPointerQueue> {
        RefCell::new(HeldPointerQueue::new(PresentationId::new(1)))
    }

    fn the_journals_place_is_that_of_the_first_event_that_waits() {
        let queue = queue();
        let hold = |event: PointerEvent, journalled_before: u64| {
            queue.borrow_mut().append_recorded(
                InputSurface::Window,
                event,
                false,
                None,
                journalled_before,
            );
        };
        assert_eq!(queue.borrow().journalled_before(), None);
        let (moved, pressed) = (pointer(1), pointer(2));
        hold(hover(moved, 1.0), 4);
        hold(down(pressed), 5);
        hold(hover(moved, 2.0), 6);
        assert_eq!(
            queue.borrow().journalled_before(),
            Some(4),
            "the move that is last holds what the first one said"
        );

        // A handler that fails ends the replay, and the rest waits on.
        let mut replay = HeldPointerReplay::begin(&queue).expect("no replay is in flight");
        let dispatched = replay.next().expect("the press is first");
        assert!(matches!(dispatched.event, PointerEvent::Down(_)));
        drop(replay);
        assert_eq!(queue.borrow().journalled_before(), Some(4));
        drain(&queue);
        assert_eq!(queue.borrow().journalled_before(), None);

        hold(down(pressed), 7);
        hold(up(pressed), 8);
        let mut replay = HeldPointerReplay::begin(&queue).expect("no replay is in flight");
        drop(replay.next());
        drop(replay);
        assert_eq!(queue.borrow().journalled_before(), Some(8));
    }

    fn latest_motion_moves_to_the_arrival_tail_across_interleaved_pointers() {
        let queue = queue();
        let first = pointer(2);
        let second = pointer(3);
        queue.borrow_mut().append(down(first));
        queue.borrow_mut().append(down(second));
        queue.borrow_mut().append(contact_move(first, 1.0));
        queue.borrow_mut().append(contact_move(second, 2.0));
        queue.borrow_mut().append(contact_move(first, 3.0));

        let events = drain(&queue);
        assert_eq!(positions(&events), vec![0.0, 0.0, 2.0, 3.0]);
    }

    fn reentrant_active_route_terminal_evicts_queued_contact_motion() {
        let queue = queue();
        let active_route = pointer(1);
        queue.borrow_mut().append(down(active_route));
        for raw in 2..=HELD_POINTER_CAPACITY as u64 {
            queue.borrow_mut().append(hover(pointer(raw), 1.0));
        }

        let mut replay = HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
        assert!(matches!(
            replay.next().map(|held| held.event),
            Some(PointerEvent::Down(_))
        ));
        queue
            .borrow_mut()
            .append_with_active_contact(contact_move(active_route, 1.0), true);
        queue
            .borrow_mut()
            .append_with_active_contact(up(active_route), true);
        replay.for_each(drop);

        let events = drain(&queue);
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], PointerEvent::Up(_)));
        assert_eq!(
            flui_interaction::events::PointerEventExt::pointer_id(&events[0]),
            Some(active_route)
        );
    }

    fn abort_after_reentrant_down_restores_only_interleaved_old_input_ahead_of_new_down() {
        let queue = queue();
        let superseded = pointer(2);
        let interleaved = pointer(3);
        queue.borrow_mut().append(down(superseded));
        queue.borrow_mut().append(contact_move(superseded, 0.5));
        queue.borrow_mut().append(up(superseded));
        queue.borrow_mut().append(down(superseded));
        queue.borrow_mut().append(down(interleaved));
        queue.borrow_mut().append(contact_move(superseded, 1.0));
        queue.borrow_mut().append(contact_move(interleaved, 2.0));
        queue.borrow_mut().append(cancel(superseded));

        {
            let mut replay =
                HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
            assert!(matches!(
                replay.next().map(|held| held.event),
                Some(PointerEvent::Down(_))
            ));
            assert!(matches!(
                replay.next().map(|held| held.event),
                Some(PointerEvent::Move(_))
            ));
            assert!(matches!(
                replay.next().map(|held| held.event),
                Some(PointerEvent::Up(_))
            ));
            assert!(matches!(
                replay.next().map(|held| held.event),
                Some(PointerEvent::Down(_))
            ));
            queue.borrow_mut().append(down(superseded));
        }

        let restored = drain(&queue);
        let restored_ids: Vec<_> = restored
            .iter()
            .map(flui_interaction::events::PointerEventExt::pointer_id)
            .collect();
        assert_eq!(
            restored_ids,
            vec![Some(interleaved), Some(interleaved), Some(superseded)]
        );
        assert_eq!(positions(&restored), vec![0.0, 2.0, 0.0]);
    }

    fn clear_during_replay_prevents_drop_from_restoring_the_detached_suffix() {
        let queue = queue();
        let id = pointer(2);
        queue.borrow_mut().append(down(id));
        queue.borrow_mut().append(contact_move(id, 1.0));

        {
            let mut replay =
                HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
            assert!(matches!(
                replay.next().map(|held| held.event),
                Some(PointerEvent::Down(_))
            ));
            queue.borrow_mut().clear();
        }

        assert!(queue.borrow().is_empty());
        assert_eq!(
            drain(&queue),
            [] as [flui_interaction::events::PointerEvent; 0]
        );
    }

    fn dropping_open_sequences_mid_replay_keeps_only_complete_epochs() {
        let queue = queue();
        let dispatched = pointer(2);
        let complete = pointer(3);
        let undispatched = pointer(4);
        queue.borrow_mut().append(down(dispatched));
        queue.borrow_mut().append(contact_move(dispatched, 1.0));
        queue.borrow_mut().append(down(complete));
        queue.borrow_mut().append(up(complete));
        queue.borrow_mut().append(down(undispatched));

        let mut replay = HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
        assert!(matches!(
            replay.next().map(|held| held.event),
            Some(PointerEvent::Down(_))
        ));
        queue.borrow_mut().drop_open_sequences();
        // A contact move for the abandoned epoch is refused from here on.
        queue.borrow_mut().append(contact_move(dispatched, 2.0));
        let rest: Vec<_> = replay.by_ref().map(|held| held.event).collect();
        replay.complete();

        let ids: Vec<_> = rest
            .iter()
            .map(flui_interaction::events::PointerEventExt::pointer_id)
            .collect();
        assert_eq!(ids, vec![Some(complete), Some(complete)]);
        assert!(matches!(rest[0], PointerEvent::Down(_)));
        assert!(matches!(rest[1], PointerEvent::Up(_)));
        assert!(queue.borrow().is_empty());
    }

    /// `N` surfaces `UiRuntime::embed_surface` embedded at the root of a
    /// mounted tree, as an embedder mints them: distinct identities of one
    /// window.
    fn embedded_surfaces<const N: usize>() -> [flui_interaction::ids::InputSurface; N] {
        let ui_runtime = crate::ui_runtime::UiRuntime::for_test();
        ui_runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(10.0, 10.0))
            .expect("root attaches");
        ui_runtime.enter(|ui_runtime| {
            ui_runtime.render_frame(&mut crate::testing::ScriptedSink::always_presents())
        });
        let root = ui_runtime
            .widgets()
            .pipeline_owner()
            .and_then(|owner| owner.with(flui_rendering::pipeline::PipelineOwner::root_id))
            .expect("a mounted tree");
        std::array::from_fn(|_| {
            ui_runtime
                .embed_surface(ui_runtime.presentation_id(), root)
                .expect("a surface identity")
        })
    }

    /// A surface `UiRuntime::embed_surface` embedded at the root of a mounted
    /// tree, as an embedder mints one.
    fn embedded_surface() -> flui_interaction::ids::InputSurface {
        let [surface] = embedded_surfaces::<1>();
        surface
    }

    /// Dropping a surface's held input removes its events, held or detached
    /// for an in-flight replay, and keeps the window's and other surfaces'.
    fn dropping_a_surface_discards_its_events_held_and_mid_replay() {
        let queue = queue();
        let dropped = embedded_surface();
        queue
            .borrow_mut()
            .append_on(dropped, down(pointer(2)), false);
        queue.borrow_mut().append(down(pointer(3)));
        queue
            .borrow_mut()
            .append_on(dropped, contact_move(pointer(2), 1.0), false);
        queue.borrow_mut().append(up(pointer(3)));
        queue.borrow_mut().drop_surface(dropped);
        let held: Vec<_> = drain(&queue)
            .iter()
            .map(flui_interaction::events::PointerEventExt::pointer_id)
            .collect();
        assert_eq!(held, [Some(pointer(3)), Some(pointer(3))]);

        queue
            .borrow_mut()
            .append_on(dropped, down(pointer(4)), false);
        queue.borrow_mut().append(down(pointer(5)));
        queue.borrow_mut().append_on(dropped, up(pointer(4)), false);
        let mut replay = HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
        assert_eq!(
            replay.next().map(|held| held.surface),
            Some(dropped),
            "the surface's Down is dispatched before the drop"
        );
        queue.borrow_mut().drop_surface(dropped);
        let rest: Vec<_> = replay
            .by_ref()
            .map(|held| (held.surface, held.event.pointer_id()))
            .collect();
        replay.complete();
        assert_eq!(
            rest,
            [(
                flui_interaction::ids::InputSurface::Window,
                Some(pointer(5))
            )],
            "the surface's detached Up is discarded"
        );
        assert!(queue.borrow().is_empty());
    }

    /// The records of `log` that report `operation`, with their `affected`.
    fn traced(log: &flui_testing::log_capture::CapturedLog, operation: &str) -> Vec<String> {
        log.records()
            .iter()
            .filter(|record| {
                record
                    .field("operation")
                    .is_some_and(|op| op.contains(operation))
            })
            .filter_map(|record| record.field("affected").map(str::to_owned))
            .collect()
    }

    /// Dropping a surface's held input counts and traces what it removed, and
    /// forgets the recorded active-route terminals of the events it removed
    /// only; a drop that removes nothing is silent. With no replay in flight
    /// it leaves nothing for a replay to discard.
    fn dropping_a_surface_counts_traces_and_prunes_terminals() {
        use flui_interaction::ids::InputSurface;

        let queue = queue();
        let [surface] = embedded_surfaces::<1>();
        queue.borrow_mut().append_on(surface, up(pointer(4)), true);
        queue
            .borrow_mut()
            .append_on(surface, hover(pointer(6), 1.0), false);
        queue
            .borrow_mut()
            .append_on(InputSurface::Window, up(pointer(5)), true);
        assert_eq!(
            queue.borrow().active_route_terminal_pointers,
            [pointer(4), pointer(5)]
        );
        assert_eq!(queue.borrow().counters.dropped_events, 0);

        let ((), log) =
            flui_testing::log_capture::capture(|| queue.borrow_mut().drop_surface(surface));
        let queue_ref = queue.borrow();
        assert_eq!(queue_ref.counters.dropped_events, 2);
        assert_eq!(
            queue_ref.active_route_terminal_pointers,
            [pointer(5)],
            "the dropped surface's terminal is forgotten, the window's stays"
        );
        assert!(
            queue_ref.replay_dropped_surfaces.is_empty(),
            "no replay is in flight to be told"
        );
        assert_eq!(
            traced(&log, "dropped a surface's held pointer input"),
            ["2"],
            "{log}"
        );
        drop(queue_ref);

        let ((), log) =
            flui_testing::log_capture::capture(|| queue.borrow_mut().drop_surface(surface));
        assert_eq!(queue.borrow().counters.dropped_events, 2);
        assert!(
            traced(&log, "dropped a surface's held pointer input").is_empty(),
            "a drop that removed nothing is not reported: {log}"
        );
    }

    /// A replay in flight is told once per surface dropped, and a cleared
    /// queue forgets what the replay was told.
    fn a_replay_in_flight_is_told_each_dropped_surface_once() {
        let queue = queue();
        let [first, second] = embedded_surfaces::<2>();
        queue.borrow_mut().append(down(pointer(2)));
        let replay = HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
        queue.borrow_mut().drop_surface(first);
        queue.borrow_mut().drop_surface(first);
        queue.borrow_mut().drop_surface(second);
        assert_eq!(queue.borrow().replay_dropped_surfaces, [first, second]);
        queue.borrow_mut().clear();
        assert!(
            queue.borrow().replay_dropped_surfaces.is_empty(),
            "a clear discards the replay's remainder, and with it the surfaces to discard from"
        );
        drop(replay);
    }

    /// A replay discards a dropped surface's remaining events before exposing
    /// another, and the queue's books follow: the reserved room, the pointers
    /// whose tail it still owes, the protected terminals and the counters. The
    /// surface's sequences the replay opened, dispatched or not, close at the
    /// drop, so their contact input is refused at admission.
    fn a_replay_discards_a_dropped_surfaces_remainder_and_its_books() {
        use flui_interaction::ids::InputSurface;

        let queue = queue();
        let [surface] = embedded_surfaces::<1>();
        queue
            .borrow_mut()
            .append_on(surface, down(pointer(8)), false);
        queue.borrow_mut().append(down(pointer(6)));
        queue.borrow_mut().append(up(pointer(6)));
        queue
            .borrow_mut()
            .append_on(surface, down(pointer(4)), false);
        queue.borrow_mut().append(down(pointer(5)));
        queue.borrow_mut().append_on(surface, up(pointer(7)), true);
        let mut replay = HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
        assert_eq!(
            open_pointers(&queue.borrow().replay_tail_open_pointers),
            [pointer(8), pointer(4), pointer(5)]
        );
        assert_eq!(
            queue.borrow().replay_active_route_terminal_pointers,
            [pointer(7)]
        );
        let opened = replay.next().expect("the surface's Down");
        assert_eq!(
            (opened.surface, opened.pointer_id()),
            (surface, Some(pointer(8)))
        );
        assert_eq!(
            open_pointers(&queue.borrow().replay_dispatched_open_pointers),
            [pointer(8)]
        );
        queue.borrow_mut().drop_surface(surface);
        assert_eq!(
            open_pointers(&queue.borrow().replay_tail_open_pointers),
            [pointer(5)],
            "the surface's undispatched Down closes at the drop"
        );
        assert!(
            open_pointers(&queue.borrow().replay_dispatched_open_pointers).is_empty(),
            "the surface's dispatched Down closes at the drop"
        );
        queue.borrow_mut().append_on(surface, up(pointer(8)), false);
        queue.borrow_mut().append_on(surface, up(pointer(4)), false);
        assert!(
            queue.borrow().events.is_empty(),
            "the closed sequences' tails are refused at admission"
        );
        assert_eq!(queue.borrow().counters.dropped_events, 2);

        let first = replay.next().expect("the window's Down");
        assert_eq!(first.pointer_id(), Some(pointer(6)));
        let queue_ref = queue.borrow();
        assert_eq!(
            queue_ref.len(),
            2,
            "the Up of 6 and the Down of 5 are what the batch still holds"
        );
        assert_eq!(
            open_pointers(&queue_ref.replay_tail_open_pointers),
            [pointer(5)]
        );
        assert!(
            queue_ref.replay_active_route_terminal_pointers.is_empty(),
            "the discarded Up was the protected terminal"
        );
        assert_eq!(queue_ref.counters.dropped_events, 4);
        drop(queue_ref);
        let rest: Vec<_> = replay
            .by_ref()
            .map(|held| (held.surface, held.event.pointer_id()))
            .collect();
        replay.complete();
        assert_eq!(
            rest,
            [
                (InputSurface::Window, Some(pointer(6))),
                (InputSurface::Window, Some(pointer(5))),
            ]
        );
        assert_eq!(
            queue.borrow().counters.dropped_events,
            0,
            "a finished replay starts the counters over"
        );
    }

    /// An iterator over a batch with a dropped surface or a superseded
    /// suffix promises no minimum, and one over an untouched batch promises
    /// every event it holds.
    fn a_replay_promises_a_minimum_only_while_its_batch_is_untouched() {
        let queue = queue();
        let [surface] = embedded_surfaces::<1>();
        for round in 0..3 {
            queue.borrow_mut().append(down(pointer(2)));
            queue.borrow_mut().append(down(pointer(3)));
            let mut replay =
                HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
            assert_eq!(replay.size_hint(), (2, Some(2)), "round {round}");
            match round {
                0 => queue.borrow_mut().drop_surface(surface),
                1 => queue.borrow_mut().append(down(pointer(3))),
                _ => {}
            }
            let expected_lower = if round == 2 { 2 } else { 0 };
            assert_eq!(
                replay.size_hint(),
                (expected_lower, Some(2)),
                "round {round}"
            );
            let rest: Vec<_> = replay.by_ref().collect();
            replay.complete();
            assert_eq!(rest.len(), if round == 1 { 1 } else { 2 }, "round {round}");
            let carried = drain(&queue).len();
            assert_eq!(carried, usize::from(round == 1), "round {round}");
        }
    }

    /// A batch dropped before it is finished restores the window's events and
    /// not those of a surface dropped meanwhile.
    fn an_unfinished_replay_restores_nothing_of_a_dropped_surface() {
        let queue = queue();
        let [surface] = embedded_surfaces::<1>();
        queue
            .borrow_mut()
            .append_on(surface, down(pointer(4)), false);
        queue.borrow_mut().append(down(pointer(5)));
        let replay = HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
        queue.borrow_mut().drop_surface(surface);
        drop(replay);
        let restored: Vec<_> = drain(&queue)
            .iter()
            .map(flui_interaction::events::PointerEventExt::pointer_id)
            .collect();
        assert_eq!(restored, [Some(pointer(5))]);
    }

    /// Whatever a replay ends with, the surfaces it was told of do not outlive
    /// it: a later replay delivers a surface's new events.
    fn a_finished_replay_forgets_the_surfaces_it_was_told_of() {
        let [surface] = embedded_surfaces::<1>();
        for cleared in [false, true] {
            let queue = queue();
            queue.borrow_mut().append(down(pointer(2)));
            queue.borrow_mut().append(down(pointer(3)));
            let mut replay =
                HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
            assert!(replay.next().is_some());
            if cleared {
                queue.borrow_mut().clear();
                queue.borrow_mut().drop_surface(surface);
                assert!(replay.next().is_none(), "a cleared replay yields nothing");
            } else {
                assert!(replay.next().is_some());
                queue.borrow_mut().drop_surface(surface);
                replay.complete();
            }
            assert!(
                queue.borrow().replay_dropped_surfaces.is_empty(),
                "cleared: {cleared}"
            );
            queue
                .borrow_mut()
                .append_on(surface, down(pointer(9)), false);
            let delivered: Vec<_> = drain(&queue)
                .iter()
                .map(flui_interaction::events::PointerEventExt::pointer_id)
                .collect();
            assert_eq!(delivered, [Some(pointer(9))], "cleared: {cleared}");
        }
    }

    /// A replay reports the events it drained, and the events a cleared
    /// replay discarded.
    fn a_replay_traces_how_many_events_it_finished_or_discarded() {
        let queue = queue();
        queue.borrow_mut().append(down(pointer(2)));
        queue.borrow_mut().append(down(pointer(3)));
        let ((), log) = flui_testing::log_capture::capture(|| {
            let drained = drain(&queue);
            assert_eq!(drained.len(), 2);
        });
        assert_eq!(traced(&log, "drained held pointer input"), ["2"], "{log}");

        queue.borrow_mut().append(down(pointer(2)));
        queue.borrow_mut().append(down(pointer(3)));
        queue.borrow_mut().append(down(pointer(4)));
        let ((), log) = flui_testing::log_capture::capture(|| {
            let mut replay =
                HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
            assert!(replay.next().is_some());
            queue.borrow_mut().clear();
            assert!(replay.next().is_none());
        });
        assert_eq!(
            traced(&log, "discarded cleared held pointer replay"),
            ["2"],
            "{log}"
        );
    }

    /// Held input replays to the surface that reported it, so a contact an
    /// embedded surface began while the tree was uncommitted stays its own.
    fn held_events_replay_to_the_surface_they_addressed() {
        let queue = queue();
        let embedded = embedded_surface();
        queue
            .borrow_mut()
            .append_on(embedded, down(pointer(2)), false);
        queue.borrow_mut().append(down(pointer(3)));
        queue
            .borrow_mut()
            .append_on(embedded, contact_move(pointer(2), 1.0), false);
        let mut replay = HeldPointerReplay::begin(&queue).expect("no replay is already in flight");
        let replayed: Vec<_> = replay
            .by_ref()
            .map(|held| (held.surface, held.event.pointer_id()))
            .collect();
        replay.complete();
        assert_eq!(
            replayed,
            [
                (embedded, Some(pointer(2))),
                (
                    flui_interaction::ids::InputSurface::Window,
                    Some(pointer(3))
                ),
                (embedded, Some(pointer(2))),
            ]
        );
    }

    /// Moves held while the tree is busy fold into one, keeping a bounded
    /// tail of their history however long the hold lasts.
    fn held_motion_keeps_a_bounded_history() {
        let queue = queue();
        let finger = pointer(2);
        queue.borrow_mut().append(down(finger));
        for x in 1..=300 {
            queue
                .borrow_mut()
                .append(contact_move(finger, f64::from(x)));
        }
        let events = drain(&queue);
        assert_eq!(positions(&events), vec![0.0, 300.0]);
        let PointerEvent::Move(update) = &events[1] else {
            panic!("the folded move")
        };
        assert_eq!(
            update.coalesced().len(),
            flui_interaction::events::PointerMove::COALESCED_HISTORY_LIMIT,
            "the latest readings stay, the rest retire"
        );
        assert_eq!(
            update
                .coalesced()
                .last()
                .map(|sample| sample.position.get().x),
            Some(299.0)
        );
    }

    /// A pointer that leaves the window leaves a hover held for a popup, whose surface tells of a
    /// leave of its own.
    ///
    /// Red-check: drop the hover of every surface, and none is held.
    /// ```diff
    /// src/held_input.rs
    /// -            Self::motion_class(held) != Some(MotionClass::Hover)
    /// -                || !held.surface.is_left_with_window()
    /// +            Self::motion_class(held) != Some(MotionClass::Hover)
    /// ```
    fn a_leave_of_the_window_keeps_a_popups_held_hover() {
        let popup = InputSurface::Popup(flui_foundation::PopupId::from_wire(
            std::num::NonZeroU64::MIN,
        ));
        let mut queue = HeldPointerQueue::new(PresentationId::new(1));
        queue.append_on(InputSurface::Window, hover(pointer(1), 1.0), false);
        queue.append_on(popup, hover(pointer(2), 2.0), false);
        queue.append_on(InputSurface::Window, down(pointer(3)), false);
        queue.drop_window_hovers();
        let held: Vec<_> = queue
            .events
            .iter()
            .map(|held| (held.surface, held.pointer_id()))
            .collect();
        assert_eq!(
            held,
            [
                (popup, Some(pointer(2))),
                (InputSurface::Window, Some(pointer(3)))
            ]
        );
    }

    #[test]
    fn held_input_reentry_matrix() {
        crate::table_test::run_table(
            "held_input_reentry_matrix",
            &[
                (
                    "the_journals_place_is_that_of_the_first_event_that_waits",
                    the_journals_place_is_that_of_the_first_event_that_waits as fn(),
                ),
                (
                    "latest_motion_moves_to_the_arrival_tail_across_interleaved_pointers",
                    latest_motion_moves_to_the_arrival_tail_across_interleaved_pointers as fn(),
                ),
                (
                    "reentrant_active_route_terminal_evicts_queued_contact_motion",
                    reentrant_active_route_terminal_evicts_queued_contact_motion as fn(),
                ),
                (
                    "abort_after_reentrant_down_restores_only_interleaved_old_input_ahead_of_new_down",
                    abort_after_reentrant_down_restores_only_interleaved_old_input_ahead_of_new_down
                        as fn(),
                ),
                (
                    "clear_during_replay_prevents_drop_from_restoring_the_detached_suffix",
                    clear_during_replay_prevents_drop_from_restoring_the_detached_suffix as fn(),
                ),
                (
                    "dropping_open_sequences_mid_replay_keeps_only_complete_epochs",
                    dropping_open_sequences_mid_replay_keeps_only_complete_epochs as fn(),
                ),
                (
                    "held_events_replay_to_the_surface_they_addressed",
                    held_events_replay_to_the_surface_they_addressed as fn(),
                ),
                (
                    "dropping_a_surface_discards_its_events_held_and_mid_replay",
                    dropping_a_surface_discards_its_events_held_and_mid_replay as fn(),
                ),
                (
                    "dropping_a_surface_counts_traces_and_prunes_terminals",
                    dropping_a_surface_counts_traces_and_prunes_terminals as fn(),
                ),
                (
                    "a_replay_in_flight_is_told_each_dropped_surface_once",
                    a_replay_in_flight_is_told_each_dropped_surface_once as fn(),
                ),
                (
                    "a_replay_discards_a_dropped_surfaces_remainder_and_its_books",
                    a_replay_discards_a_dropped_surfaces_remainder_and_its_books as fn(),
                ),
                (
                    "a_replay_promises_a_minimum_only_while_its_batch_is_untouched",
                    a_replay_promises_a_minimum_only_while_its_batch_is_untouched as fn(),
                ),
                (
                    "an_unfinished_replay_restores_nothing_of_a_dropped_surface",
                    an_unfinished_replay_restores_nothing_of_a_dropped_surface as fn(),
                ),
                (
                    "a_finished_replay_forgets_the_surfaces_it_was_told_of",
                    a_finished_replay_forgets_the_surfaces_it_was_told_of as fn(),
                ),
                (
                    "a_replay_traces_how_many_events_it_finished_or_discarded",
                    a_replay_traces_how_many_events_it_finished_or_discarded as fn(),
                ),
                (
                    "a_leave_of_the_window_keeps_a_popups_held_hover",
                    a_leave_of_the_window_keeps_a_popups_held_hover as fn(),
                ),
                (
                    "held_motion_keeps_a_bounded_history",
                    held_motion_keeps_a_bounded_history as fn(),
                ),
            ],
        );
    }
}

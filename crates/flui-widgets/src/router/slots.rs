//! The shells `Branches` mounts for the runs inside a branched one (ADR-0443
//! §4), as the Router that owns the runs sees them.
//!
//! The run of the top entry is shown. The others are those the branched run
//! parked, and those below the top one in the same branch, whose prefix has
//! parameters. No page stands for a slot: the Router takes the top entry off
//! the stack itself when that leaves the slot below it shown.

use std::rc::Rc;

use flui_foundation::panic::FirstPanic;

use super::level::RouteValue;
use super::routable::Routable;
use super::router::{RouterEntry, RouterShared};
use super::run::{PageContent, PageContents, RunKey, RunPath, ShellRoute, Slot};
use crate::navigator::NavigatorHandle;
use crate::navigator::maybe_pop::{PopAnswer, PopRequest, tell, tell_entry_left};
use crate::navigator::page_stack::PageStack;
use crate::navigator::pop_scope::{PopEntryRegistry, PopOutcome};
use crate::navigator::route::AnyResult;

impl<R: Routable> RouterShared<R> {
    /// Whether `Branches` shows `run`.
    pub(super) fn places_slots(&self, run: RunKey) -> bool {
        self.runs
            .borrow()
            .get(&run)
            .and_then(|record| record.outlet.as_ref())
            .is_some_and(|placement| placement.places_slots())
    }

    /// The runs one level inside `within`, on the stack and parked.
    pub(super) fn slots_in(&self, within: RunKey) -> Vec<Slot> {
        let Some(depth) = self.runs.borrow().get(&within).map(|record| record.depth) else {
            return Vec::new();
        };
        let held = self.entries_in(within);
        let shown = held.last().and_then(|top| top.runs.get(depth).copied());
        let parked = self.parked_entries.borrow();
        let parked = parked.iter().filter(|parked| parked.branched == within);
        let runs = self.runs.borrow();
        let mut slots: Vec<Slot> = Vec::new();
        for entry in held.iter().chain(parked.flat_map(|it| &it.entries)) {
            if let Some(&run) = entry.runs.get(depth)
                && !slots.iter().any(|slot| slot.run == run)
                && let Some(record) = runs.get(&run)
            {
                slots.push(Slot {
                    run,
                    record: record.id.clone(),
                    bottom: (entry.key, entry.revision),
                    shown: Some(run) == shown,
                });
            }
        }
        slots
    }

    /// The shell of `run`, for the `Branches` that shows `within`, built from
    /// the run's bottom entry under the scopes its `Outlet` and the run's
    /// handles read.
    pub(super) fn slot_content(&self, within: RunKey, run: RunKey) -> Option<PageContent> {
        let placement = {
            let runs = self.runs.borrow();
            runs.get(&within)?.outlet.clone()?
        };
        let bottom = self.entries_in(run).into_iter().next()?.route;
        let shell = Rc::new(ShellRoute::new(
            self.this.clone(),
            run,
            Rc::clone(&bottom) as RouteValue,
        ));
        let scope = placement.nested_scope(run, &*bottom, &shell);
        Some(Rc::new(self.scoped_shell(
            run,
            &shell,
            scope,
            placement.page(),
        )))
    }

    /// Build the `Branches` that shows `run` again when it was built from
    /// other slots than those of now, and the entries of the pages in a slot
    /// that is shown or hidden by it: what they answer for themselves changed.
    pub(super) fn sync_slots(&self, run: RunKey) {
        let slots = self.slots_in(run);
        let (turned, parts, placement) = {
            let mut runs = self.runs.borrow_mut();
            let Some(record) = runs.get_mut(&run).filter(|record| record.slots != slots) else {
                return;
            };
            let was_shown = |slot: &Slot| {
                let before = record.slots.iter().find(|it| it.record == slot.record);
                before.is_some_and(|before| before.shown)
            };
            let turned: Vec<RunKey> = slots
                .iter()
                .filter(|slot| slot.shown != was_shown(slot))
                .map(|slot| slot.run)
                .collect();
            record.slots.clone_from(&slots);
            (turned, record.parts.clone(), record.outlet.clone())
        };
        for (record, part) in parts {
            if let Some(part) = part.upgrade() {
                let slot = slots.iter().find(|slot| slot.record == record);
                part.set_shown(slot.is_some_and(|slot| slot.shown));
            }
        }
        for slot in turned {
            for inside in self.runs_inside(slot) {
                if let Some(navigator) = self.outlet_of(inside) {
                    navigator.refresh_pages();
                }
            }
        }
        if let Some(placement) = placement {
            placement.rebuild();
        }
    }

    /// `run` and the runs inside it, on the stack and parked.
    fn runs_inside(&self, run: RunKey) -> Vec<RunKey> {
        let (stack, parked) = (self.stack.borrow(), self.parked_entries.borrow());
        let mut inside = vec![run];
        for entry in stack.iter().chain(parked.iter().flat_map(|it| &it.entries)) {
            let deeper = entry.runs.iter().skip_while(|held| **held != run).skip(1);
            for &held in deeper {
                if !inside.contains(&held) {
                    inside.push(held);
                }
            }
        }
        inside
    }

    /// Whether what `page_contents` stands for is in a slot that is not shown: parked,
    /// or below the top entry's.
    pub(super) fn slot_is_hidden(&self, page_contents: PageContents) -> bool {
        let beside = {
            let (stack, parked) = (self.stack.borrow(), self.parked_entries.borrow());
            let stands = |entry: &&RouterEntry<R>| page_contents.stands_for(entry);
            let Some(entry) = stack.iter().rev().find(stands) else {
                return parked
                    .iter()
                    .flat_map(|it| &it.entries)
                    .any(|it| stands(&it));
            };
            let shared = stack.last().map_or(0, |top| entry.shared_depth(top));
            // The run of the entry beside the top entry's own, if there is one.
            entry
                .runs
                .get(shared)
                .and(entry.runs[..shared].last())
                .copied()
        };
        beside.is_some_and(|within| self.places_slots(within))
    }

    /// How many runs hold both the top entry and the slot below its own, which
    /// a pop of the top entry shows: the last of them is one `Branches` shows.
    /// `None` when the top entry shares its innermost run with the entry below
    /// it, or leaves a run no `Branches` shows.
    pub(super) fn depth_of_slot_below(&self) -> Option<usize> {
        let (shared, runs) = {
            let stack = self.stack.borrow();
            let [.., below, top] = &stack[..] else {
                return None;
            };
            let shared = below.shared_depth(top);
            (shared, RunPath::from_slice(&top.runs[..shared]))
        };
        let last = *runs.last()?;
        self.places_slots(last).then_some(shared)
    }

    /// Ask the top entry, whose slot has another [below
    /// it](Self::depth_of_slot_below) and whose pages let it leave, to go with
    /// the value of `request`: the scopes in the slot's shell first, then a
    /// blocker.
    pub(super) fn ask_slot(&self, request: &mut PopRequest) -> PopAnswer {
        let Some((depth, top)) = self.depth_of_slot_below().zip(self.top_key()) else {
            return PopAnswer::Stayed;
        };
        let scopes = self.top_scopes(depth);
        if scopes.iter().any(PopEntryRegistry::is_hearing) {
            return PopAnswer::Busy;
        }
        if scopes.iter().any(PopEntryRegistry::any_vetoes) {
            let value = request.value.as_ref();
            tell(&scopes, PopOutcome::Refused, value, &mut request.failure);
            request.failure.retire(scopes);
            return PopAnswer::Refused { left: false };
        }
        // A blocker may navigate.
        if self.blocks_navigator_pop_into(None, &mut request.failure) {
            request.failure.retire(scopes);
            return PopAnswer::Refused { left: false };
        }
        request.failure.retire(scopes);
        if self.top_key() != Some(top) || !self.pop_slot(&mut request.value) {
            return PopAnswer::Stayed;
        }
        PopAnswer::Popped
    }

    /// Pop the top entry, whose slot has another [below
    /// it](Self::depth_of_slot_below), with the value taken out of `result`.
    /// The scopes of the pages in the slot and of its shell hear it, as they do
    /// of a pop a navigator makes, once the stack and the navigators are without
    /// it.
    pub(super) fn pop_slot(&self, result: &mut Option<AnyResult>) -> bool {
        // Told also when a callback, or the value's `Drop`, panics.
        let _told = self.announce_on_exit();
        let Some((depth, top)) = self.depth_of_slot_below().zip(self.top_entry()) else {
            return false;
        };
        let Some(shell) = self.navigator().ok().and_then(|outer| outer.current()) else {
            return false;
        };
        // Read while the entry stands: what it leaves behind forgets them.
        let scopes = self.top_scopes(depth);
        let awaited = self.claim(top.key);
        let mut failure = FirstPanic::new();
        let left = self.take_top();
        // The value goes with this pop, which tells them itself.
        drop(self.take_left_slots(top.runs[depth - 1]));
        for &run in &top.runs {
            failure.contain(|| self.sync_run(run));
        }
        failure.retire(left);
        failure.retire(top);
        tell_entry_left(shell, scopes, awaited, result.take(), &mut failure);
        failure.resume();
        true
    }

    /// The scopes that hear a pop of the top entry inside its `depth` outermost
    /// runs, innermost first: those of its pages, and those in the shell of the
    /// slot it leaves with.
    fn top_scopes(&self, depth: usize) -> Vec<PopEntryRegistry> {
        let scopes_of = |inner: NavigatorHandle| {
            let page = inner.current().filter(|page| self.owns(*page))?;
            inner.route_scopes(page)
        };
        let pages = self.placements_inside(depth).into_iter();
        pages
            .filter_map(scopes_of)
            .chain(self.top_shell_scopes(depth))
            .flat_map(|scopes| scopes.hearers())
            .collect()
    }

    /// The scopes in the shell of the top entry's slot, inside its `depth`
    /// outermost runs.
    fn top_shell_scopes(&self, depth: usize) -> Option<PopEntryRegistry> {
        let top = self.top_entry()?;
        let (within, run) = (top.runs.get(depth.checked_sub(1)?)?, top.runs.get(depth)?);
        let runs = self.runs.borrow();
        let slot = &runs.get(run)?.id;
        let (_, part) = runs.get(within)?.parts.iter().find(|(of, _)| of == slot)?;
        Some(part.upgrade()?.registry().clone())
    }
}

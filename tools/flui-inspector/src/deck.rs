//! What the panes of the player show, and where in the trace a person is.

use std::rc::Rc;
use std::sync::Arc;

use flui::prelude::*;
use flui::scheduler::TaskToken;
use flui::view::background::{Background, BackgroundCapability};
use flui::view::{SignalError, SignalWriteExt, WriterSource};
use flui_driver::protocol::tree::{ElementId, ElementRef};

use crate::look::{Chosen, Look, Way};
use crate::recording::{Moment, Place, Recording, Side, Step};
use crate::tree::{Pick, TreeKind};

/// Which of the steps are gone through, in the trace's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reel(Rc<[usize]>);

impl Reel {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// The step on the row `row`.
    pub(crate) fn step(&self, row: usize) -> Option<usize> {
        self.0.get(row).copied()
    }

    /// How many rows at the start hold steps that are `among` what is asked for: the first of all
    /// steps are, and none after one that is not.
    pub(crate) fn rows(&self, among: impl Fn(usize) -> bool) -> usize {
        self.0.partition_point(|&step| among(step))
    }

    /// The row of `step`, or of the last one before it.
    pub(crate) fn row_at(&self, step: usize) -> usize {
        self.rows(|listed| listed <= step).saturating_sub(1)
    }

    /// The steps that are listed next to `step`: the one before it and the one after it.
    fn neighbours(&self, step: usize) -> (Option<usize>, Option<usize>) {
        let before = self.rows(|listed| listed < step);
        let before = before.checked_sub(1).and_then(|row| self.step(row));
        (before, self.step(self.rows(|listed| listed <= step)))
    }
}

/// The signals the panes of the player read and write. Two decks are equal when they are the same
/// one.
#[derive(Debug, Clone)]
pub(crate) struct Deck {
    /// The window at the place, and what of it is looked at.
    pub(crate) look: Look,
    pub(crate) recording: Arc<Recording>,
    /// Where a person is.
    pub(crate) place: Signal<Place>,
    /// The last place that was read; none before the first.
    pub(crate) moment: Signal<Option<Rc<Moment>>>,
    /// Whether the steps that read the app and did no more are gone through too.
    pub(crate) reads: Signal<bool>,
    /// Whether the elements of the window are listed in place of the steps.
    pub(crate) elements: Signal<bool>,
    every: Reel,
    acts: Reel,
}

impl PartialEq for Deck {
    fn eq(&self, other: &Self) -> bool {
        self.look == other.look
    }
}

impl Deck {
    /// The deck of `recording`, at the first step that failed, and the task that reads the place a
    /// person goes to, for as long as the token is held; none where the window has no background
    /// work.
    pub(crate) fn open(
        ctx: &dyn LifecycleContext,
        recording: Arc<Recording>,
    ) -> (Self, Option<TaskToken>) {
        let steps = recording.steps();
        let every: Reel = Reel((0..steps.len()).collect());
        let acts = Reel(
            (0..steps.len())
                .filter(|&at| !steps[at].only_reads)
                .collect(),
        );
        let first = steps
            .iter()
            .position(|step| step.failure.is_some())
            .or(acts.step(0))
            .unwrap_or(0);
        let place = recording.place(first, Side::Before);
        let element = steps.get(first).and_then(|step| step.element);
        let deck = Self {
            look: Look::at(
                ctx,
                TreeKind::Semantics,
                element.map(pick),
                "The trace does not hold what the window showed here.",
            ),
            place: ctx.signal(place),
            moment: ctx.signal(None),
            // A trace that only read has nothing else to go through.
            reads: ctx.signal(acts.len() == 0),
            elements: ctx.signal(false),
            every,
            acts,
            recording,
        };
        let background = ctx.capability::<BackgroundCapability>().ok();
        let reading = background
            .zip(ctx.async_driver())
            .map(|(background, tasks)| {
                let reading = deck.clone().read(background, ctx.writer_source());
                tasks.spawn_local(Box::pin(async move {
                    // Refused only once the player's element has gone, and this task goes with it.
                    let _ = reading.await;
                }))
            });
        (deck, reading)
    }

    /// Reads each place a person goes to, one after another: while they drag through the trace the
    /// window follows as fast as it is read.
    async fn read(self, background: Background, writer: WriterSource) -> Result<(), SignalError> {
        let mut shown = None;
        loop {
            let place = writer.write(|ctx| self.place.peek(ctx, |place| *place))?;
            if shown == Some(place) {
                self.look.asked.notified().await;
                continue;
            }
            let recording = Arc::clone(&self.recording);
            let read = background.compute(move || recording.moment(place));
            // One whose reading was lost has nothing to show, as one that the trace does not hold.
            let mut moment = read.into_future().await.ok().flatten();
            shown = Some(place);
            writer.write(|ctx| {
                let scene = moment.as_mut().and_then(|moment| moment.scene.take());
                self.look.scene.set(ctx, scene.map(Rc::new))?;
                self.moment.set(ctx, moment.map(Rc::new))
            })?;
        }
    }

    pub(crate) fn steps(&self) -> &[Step] {
        self.recording.steps()
    }

    /// The steps that are gone through, `reads` among them or not.
    pub(crate) fn reel(&self, reads: bool) -> &Reel {
        if reads { &self.every } else { &self.acts }
    }

    /// Goes to `place`; another step has its own element chosen.
    pub(crate) fn go(&self, ctx: &mut EventContext<'_>, place: Place) -> Result<(), SignalError> {
        let was = self.place.peek(ctx, |place| *place)?;
        if place == was || place.step >= self.steps().len() {
            return Ok(());
        }
        self.place.set(ctx, place)?;
        self.look.pointed.set(ctx, None)?;
        if place.step != was.step {
            let element = self.steps()[place.step].element;
            self.look.chosen.set_if_changed(ctx, element.map(pick))?;
        }
        self.look.asked.notify_one();
        Ok(())
    }

    /// Goes to `side` of the step a person is at.
    pub(crate) fn turn(&self, ctx: &mut EventContext<'_>, side: Side) -> Result<(), SignalError> {
        let place = self.place.peek(ctx, |place| *place)?;
        self.go(ctx, Place { side, ..place })
    }

    /// Chooses `element` of the window a person sees on `side`.
    pub(crate) fn choose(
        &self,
        ctx: &mut EventContext<'_>,
        side: Side,
        element: ElementRef,
    ) -> Result<(), SignalError> {
        self.turn(ctx, side)?;
        self.look.choose(ctx, Some(pick(element)))
    }

    /// The place one look further `way` than `from`, among the steps `reel` holds: from before a step
    /// to after it, then before the next one.
    pub(crate) fn beside(&self, from: Place, way: Way, reel: &Reel) -> Option<Place> {
        let is_at = |place: &Place| match way {
            Way::Back => *place < from,
            Way::On => *place > from,
        };
        let (before, after) = reel.neighbours(from.step);
        let places = |step: usize| {
            let sides = self.steps().get(step).map(Step::sides);
            let sides = sides.into_iter().flatten();
            sides.map(move |side| Place { step, side })
        };
        match way {
            Way::Back => before
                .into_iter()
                .chain([from.step])
                .flat_map(places)
                .rfind(is_at),
            Way::On => [from.step]
                .into_iter()
                .chain(after)
                .flat_map(places)
                .find(is_at),
        }
    }

    /// The place before the next step `way` than `from` that failed.
    pub(crate) fn next_failure(&self, from: Place, way: Way) -> Option<Place> {
        let failed = |&step: &usize| self.steps()[step].failure.is_some();
        let step = match way {
            Way::Back => (0..from.step).rev().find(failed),
            Way::On => (from.step + 1..self.steps().len()).find(failed),
        }?;
        Some(self.recording.place(step, Side::Before))
    }
}

fn pick(element: ElementRef) -> Chosen {
    Chosen::Node(Pick::recorded(element))
}

/// The number of the element that `chosen` is, if it is one.
pub(crate) fn element_id(chosen: &Pick) -> Option<ElementId> {
    match chosen.handle() {
        crate::tree::Handle::Element(element) => Some(*element),
        crate::tree::Handle::Inspected(_) => None,
    }
}

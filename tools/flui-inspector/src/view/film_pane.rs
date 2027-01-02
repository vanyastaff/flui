//! The steps of the trace as a strip: how long each took and which failed. Going along it plays the
//! trace, from the window before a step to the one after it.

use std::any::Any;
use std::rc::Rc;

use flui::geometry::Rect;
use flui::interaction::FocusNode;
use flui::painting::paint::Paint;
use flui::painting::typography::{TextOverflow, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter};
use flui::prelude::*;
use flui::semantics::NumericRange;
use flui::view::SignalError;
use flui::widgets::ExcludeSemantics;

use super::along::{Along, leap, strip};
use crate::deck::{Deck, Reel};
use crate::facts::step::summary;
use crate::look::Way;
use crate::recording::{Place, Side, Step};

/// How wide a step is at most, the gap before the next one with it.
const WIDEST: f64 = 28.0;

/// How wide the line is that marks a step too narrow to be seen.
const CURSOR: f64 = 3.0;

/// The pane of the strip.
#[derive(Clone, PartialEq, StatefulView)]
pub(super) struct FilmPane {
    pub(super) deck: Deck,
}

pub(super) struct FilmPaneState {
    /// The step under the pointer.
    pointed: Signal<Option<usize>>,
    /// Has the arrow keys go through the trace.
    focus: Rc<FocusNode>,
}

impl StatefulView for FilmPane {
    type State = FilmPaneState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> FilmPaneState {
        FilmPaneState {
            pointed: ctx.signal(None),
            focus: FocusNode::with_debug_label("Trace"),
        }
    }
}

impl ViewState<FilmPane> for FilmPaneState {
    fn build(&self, view: &FilmPane, ctx: &dyn BuildContext) -> impl IntoView {
        let deck = view.deck.clone();
        let film = Film {
            reel: deck.reel(deck.reads.get(ctx)).clone(),
            place: deck.place.get(ctx),
            deck,
            pointed: self.pointed,
            focus: Rc::clone(&self.focus),
        };
        Padding::symmetric(12.0, 6.0).child(
            Column::new((Legend(film.clone()), film))
                .spacing(4.0)
                .cross_axis_alignment(CrossAxisAlignment::Stretch),
        )
    }
}

/// The strip, to point at, to go along and to step through with the arrow keys.
#[derive(Clone, StatelessView)]
struct Film {
    deck: Deck,
    reel: Reel,
    place: Place,
    pointed: Signal<Option<usize>>,
    focus: Rc<FocusNode>,
}

impl PartialEq for Film {
    fn eq(&self, other: &Self) -> bool {
        // The rest is the pane's own, and the same for as long as it stands.
        self.deck == other.deck && self.reel == other.reel && self.place == other.place
    }
}

impl Film {
    /// The strip as a person has it by now.
    fn now(&self, ctx: &EventContext<'_>) -> Result<Self, SignalError> {
        let reads = self.deck.reads.peek(ctx, |reads| *reads)?;
        Ok(Self {
            reel: self.deck.reel(reads).clone(),
            place: self.deck.place.peek(ctx, |place| *place)?,
            ..self.clone()
        })
    }

    /// The step a person is at.
    fn current(&self) -> Option<&Step> {
        self.deck.steps().get(self.place.step)
    }

    fn beside(&self, way: Way) -> Option<Place> {
        self.deck.beside(self.place, way, &self.reel)
    }

    /// Goes to `place`, if it is one. A pointer that was left over the strip tells of its step no
    /// more.
    fn go(&self, ctx: &mut EventContext<'_>, place: Option<Place>) -> Result<(), SignalError> {
        if let Some(place) = place {
            self.deck.go(ctx, place)?;
            self.pointed.set_if_changed(ctx, None)?;
        }
        Ok(())
    }

    /// Goes to the step on the row `row`.
    fn go_to_row(&self, ctx: &mut EventContext<'_>, row: usize) -> Result<(), SignalError> {
        let step = self.reel.step(row);
        let place = step.map(|step| self.deck.recording.place(step, Side::Before));
        self.go(ctx, place)
    }

    /// The place that is drawn on `cell`: before a step on its left half, after it on the right one.
    fn place_on(&self, cell: Cell) -> Option<Place> {
        let step = self.reel.step(cell.row)?;
        let mut sides = self.deck.steps()[step].sides();
        let side = if cell.is_right {
            sides.last()
        } else {
            sides.next()
        };
        Some(Place { step, side: side? })
    }

    /// Goes to the next step `way` that failed.
    fn go_to_failure(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError> {
        let film = self.now(ctx)?;
        film.go(ctx, film.deck.next_failure(film.place, way))
    }
}

impl Along for Film {
    const LABEL: &'static str = "Trace";
    const IDENTIFIER: &'static str = "film";
    const HEIGHT: f64 = 48.0;

    fn told(&self) -> String {
        self.current().map_or_default(|step| {
            let side = self.place.side.name().to_lowercase();
            format!("{side} {}", summary(step))
        })
    }

    fn numbers(&self) -> Option<NumericRange> {
        let number = |row: usize| {
            let step = self.reel.step(row)?;
            Some(as_number(self.deck.steps()[step].seq))
        };
        let last = self.reel.len().checked_sub(1)?;
        let (first, last) = (number(0)?, number(last)?);
        // A step that is listed no more may be past either end.
        let told = as_number(self.current()?.seq).clamp(first, last);
        NumericRange::try_new(told, first, last, 1.0).ok()
    }

    fn has_next(&self, way: Way) -> bool {
        self.beside(way).is_some()
    }

    fn step(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError> {
        let film = self.now(ctx)?;
        film.go(ctx, film.beside(way))
    }

    fn go_to_end(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError> {
        let film = self.now(ctx)?;
        let row = match way {
            Way::Back => 0,
            Way::On => film.reel.len().saturating_sub(1),
        };
        film.go_to_row(ctx, row)
    }

    fn go_to_number(&self, ctx: &mut EventContext<'_>, number: f64) -> Result<(), SignalError> {
        let steps = self.deck.steps();
        let row = self.reel.rows(|step| as_number(steps[step].seq) <= number);
        self.go_to_row(ctx, row.saturating_sub(1))
    }

    fn go_to_point(
        &self,
        ctx: &mut EventContext<'_>,
        x: f64,
        width: f64,
    ) -> Result<(), SignalError> {
        let cell = StepSpacing::new(width, self.reel.len()).nearest_to(x);
        let place = cell.and_then(|cell| self.place_on(cell));
        place.map_or(Ok(()), |place| self.deck.go(ctx, place))
    }

    fn point_at(
        &self,
        ctx: &mut EventContext<'_>,
        x: Option<f64>,
        width: f64,
    ) -> Result<(), SignalError> {
        let cell = x.and_then(|x| StepSpacing::new(width, self.reel.len()).cell_at(x));
        let step = cell.and_then(|cell| self.reel.step(cell.row));
        self.pointed.set_if_changed(ctx, step)?;
        Ok(())
    }
}

impl StatelessView for Film {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let inks = Inks::of(&Theme::of(ctx).color_scheme);
        let pointed = self.pointed.get(ctx);
        let film = self.clone();
        strip(self, &self.focus, move |width| Cells {
            spacing: StepSpacing::new(width, film.reel.len()),
            film: film.clone(),
            pointed,
            inks,
        })
    }
}
/// The number of a step, as assistive technology is told it.
#[expect(
    clippy::cast_precision_loss,
    reason = "a trace has a million steps at most"
)]
const fn as_number(seq: u64) -> f64 {
    seq as f64
}

/// Where the steps are drawn: from the left end, each as wide as the others.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StepSpacing {
    width: f64,
    count: usize,
    /// From one step to the next.
    pitch: f64,
}

impl StepSpacing {
    fn new(width: f64, count: usize) -> Self {
        Self {
            width,
            count,
            pitch: (width / length(count).max(1.0)).min(WIDEST),
        }
    }

    /// Where `x` is, if a step is drawn there.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is not less than none, and past the last row it is refused"
    )]
    fn cell_at(self, x: f64) -> Option<Cell> {
        let at = x / self.pitch;
        let cell = Cell {
            row: at as usize,
            is_right: at.fract() >= 0.5,
        };
        (at >= 0.0 && cell.row < self.count).then_some(cell)
    }

    /// The place on the strip that is the nearest to `x`; none on a strip of nothing.
    fn nearest_to(self, x: f64) -> Option<Cell> {
        let last = self.count.checked_sub(1)?;
        let end = Cell {
            row: if x < 0.0 { 0 } else { last },
            is_right: x >= 0.0,
        };
        Some(self.cell_at(x).unwrap_or(end))
    }
}

/// A point on the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    /// The row of the step that is drawn there.
    row: usize,
    /// Whether it is on the right half of it.
    is_right: bool,
}

/// `count` as a length is reckoned from it.
#[expect(
    clippy::cast_precision_loss,
    reason = "a trace has a million rows at most"
)]
const fn length(count: usize) -> f64 {
    count as f64
}

/// The colours of the strip.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Inks {
    act: Color,
    read: Color,
    failed: Color,
    /// The ground under the step a person is at, and under the side of it that is shown.
    chosen: Color,
    side: Color,
    pointed: Color,
    cursor: Color,
}

impl Inks {
    fn of(colors: &ColorScheme) -> Self {
        Self {
            act: colors.primary,
            read: colors.outline,
            failed: colors.error,
            chosen: colors.primary.with_opacity(0.15),
            side: colors.primary.with_opacity(0.3),
            pointed: colors.primary.with_opacity(0.08),
            cursor: colors.on_surface,
        }
    }
}

/// Draws the steps.
#[derive(PartialEq)]
struct Cells {
    film: Film,
    spacing: StepSpacing,
    pointed: Option<usize>,
    inks: Inks,
}

impl std::fmt::Debug for Cells {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cells").finish_non_exhaustive()
    }
}

impl CustomPainter for Cells {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let Self {
            film,
            spacing,
            inks,
            ..
        } = self;
        let height = ctx.size().height;
        let Place { step: at, side } = film.place;
        // Many steps on one pixel are one bar, of the one that failed or else took the longest.
        let mut drawn: Option<Bar> = None;
        for row in 0..film.reel.len() {
            let Some(step) = film.reel.step(row) else {
                break;
            };
            let left = length(row) * spacing.pitch;
            let ground = |left: f64, width: f64| Rect::from_ltwh(left, 0.0, width.max(1.5), height);
            if step == at {
                let half = spacing.pitch / 2.0;
                let of_side = match side {
                    Side::Before => left,
                    Side::After => left + half,
                };
                let whole = ground(left, spacing.pitch);
                ctx.canvas().draw_rect(whole, &Paint::fill(inks.chosen));
                let shown = ground(of_side, half);
                ctx.canvas().draw_rect(shown, &Paint::fill(inks.side));
            } else if self.pointed == Some(step) {
                let whole = ground(left, spacing.pitch);
                ctx.canvas().draw_rect(whole, &Paint::fill(inks.pointed));
            }
            let bar = Bar::of(&film.deck.steps()[step], left.floor());
            drawn = Some(match drawn {
                Some(last) if last.left < bar.left || spacing.pitch >= 1.0 => {
                    last.draw(ctx, spacing.pitch, inks);
                    bar
                }
                Some(last) => last.max(bar),
                None => bar,
            });
        }
        if let Some(last) = drawn {
            last.draw(ctx, spacing.pitch, inks);
        }
        // Where a step is narrow, the ground under it is not seen between the bars of its neighbours.
        if spacing.pitch < CURSOR * 2.0 && film.current().is_some() {
            let left = length(film.reel.row_at(at)) * spacing.pitch;
            let left = (left + spacing.pitch / 2.0 - CURSOR / 2.0).max(0.0);
            let line = Rect::from_ltwh(left, 0.0, CURSOR, height);
            ctx.canvas().draw_rect(line, &Paint::fill(inks.cursor));
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// How long a step took, as a bar.
#[derive(Debug, Clone, Copy)]
struct Bar {
    left: f64,
    /// Of the strip's height, from 0 to 1.
    part: f64,
    failed: bool,
    only_reads: bool,
}

impl Bar {
    fn of(step: &Step, left: f64) -> Self {
        // A step takes a millisecond or a minute: each length is ten times the one before it.
        const FULL: f64 = 4.0;
        let ms = step.took.unwrap_or_default().as_secs_f64() * 1000.0;
        Self {
            left,
            part: (ms.max(1.0).log10() / FULL).clamp(0.08, 1.0),
            failed: step.failure.is_some(),
            only_reads: step.only_reads,
        }
    }

    /// The one of the two that is seen where they lie on one pixel.
    fn max(self, other: Self) -> Self {
        if (other.failed, other.part) > (self.failed, self.part) {
            other
        } else {
            self
        }
    }

    fn draw(self, ctx: &mut CustomPaintContext<'_>, pitch: f64, inks: &Inks) {
        let (room, margin) = (ctx.size().height, 4.0);
        let height = self.part * (room - 2.0 * margin);
        let width = (pitch - 2.0).max(1.0);
        let at = Rect::from_ltwh(self.left, room - margin - height, width, height);
        let ink = if self.failed {
            inks.failed
        } else if self.only_reads {
            inks.read
        } else {
            inks.act
        };
        ctx.canvas().draw_rect(at, &Paint::fill(ink));
    }
}

/// The step that is pointed at or gone to in words, and the way from one that failed to the next.
#[derive(Clone, PartialEq, StatelessView)]
struct Legend(Film);

impl StatelessView for Legend {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let Self(film) = self;
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let pointed = film.pointed.get(ctx);
        let step = pointed.and_then(|step| film.deck.steps().get(step));
        let told = step.or_else(|| film.current()).map(summary);
        let small = TextStyle::new().with_font_size(12.0);
        // The strip tells of a step itself.
        let told = ExcludeSemantics::new().child(
            Text::new(told.unwrap_or_default())
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis)
                .style(small.with_color(colors.on_surface)),
        );
        let mut parts = vec![Expanded::new(told).boxed()];
        for (way, name) in [(Way::Back, "Previous failure"), (Way::On, "Next failure")] {
            let go = film.deck.next_failure(film.place, way).map(|_| {
                let film = film.clone();
                move |ctx: &mut EventContext<'_>| film.go_to_failure(ctx, way)
            });
            parts.push(leap(name, colors, go));
        }
        Row::new(parts)
            .spacing(12.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
    }
}

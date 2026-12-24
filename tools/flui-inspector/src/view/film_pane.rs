//! The steps of the trace as a strip: how long each took and which failed. Going along it plays the
//! trace, from the window before a step to the one after it.

use std::any::Any;
use std::rc::Rc;

use flui::geometry::{Offset, Rect, Size};
use flui::interaction::{
    FocusNode, Key, KeyEvent, KeyEventResult, KeyState, NamedKey, PointerDispatch, PointerEventExt,
    TapUpDetails,
};
use flui::painting::paint::Paint;
use flui::painting::typography::{TextOverflow, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter};
use flui::prelude::*;
use flui::semantics::NumericRange;
use flui::view::SignalError;
use flui::widgets::{DragSlot, ExcludeSemantics, Focus, FocusRing};

use crate::deck::{Deck, Reel};
use crate::facts::step::summary;
use crate::look::Way;
use crate::recording::{Place, Side, Step};

/// How high the strip is.
const FILM: f64 = 48.0;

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
    fn step(&self) -> Option<&Step> {
        self.deck.steps().get(self.place.step)
    }

    fn beside(&self, way: Way) -> Option<Place> {
        self.deck.beside(self.place, way, &self.reel)
    }

    /// The numbers of the steps as a reader of the screen goes through them.
    fn numbers(&self) -> Option<NumericRange> {
        let number = |row: usize| {
            let step = self.reel.step(row)?;
            Some(as_number(self.deck.steps()[step].seq))
        };
        let last = self.reel.len().checked_sub(1)?;
        let (first, last) = (number(0)?, number(last)?);
        let told = as_number(self.step()?.seq).clamp(first, last);
        NumericRange::try_new(told, first, last, 1.0).ok()
    }

    /// Goes where `event` means, if it means a place.
    fn press(&self, ctx: &mut EventContext<'_>, event: &KeyEvent) -> KeyEventResult {
        if !matches!(event.state, KeyState::Down(_)) || !event.modifiers.is_empty() {
            return KeyEventResult::Ignored;
        }
        let end = |row: usize| {
            let step = self.reel.step(row)?;
            Some(self.deck.recording.place(step, Side::Before))
        };
        let place = match event.key {
            Key::Named(NamedKey::ArrowLeft) => self.beside(Way::Back),
            Key::Named(NamedKey::ArrowRight) => self.beside(Way::On),
            Key::Named(NamedKey::Home) => end(0),
            Key::Named(NamedKey::End) => end(self.reel.len().saturating_sub(1)),
            _ => return KeyEventResult::Ignored,
        };
        if let Some(place) = place {
            // Refused only once the pane has gone, and its trace with it. A pointer that was left over
            // the strip tells of its step no more.
            let _ = self.deck.go(ctx, place);
            let _ = self.pointed.set_if_changed(ctx, None);
        }
        KeyEventResult::Handled
    }

    /// The strip as wide as `spread` has it, and what a pointer does to it.
    fn strip(&self, spread: Spread, inks: Inks, pointed: Option<usize>) -> impl IntoView + use<> {
        let hover = {
            let film = self.clone();
            move |ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
                let at = dispatch.local.position();
                let place = at.and_then(|at| film.place_at(spread, at.dx));
                film.pointed
                    .set_if_changed(ctx, place.map(|place| place.step))?;
                Ok::<_, SignalError>(())
            }
        };
        let pointed_at = self.pointed;
        let leave = move |ctx: &mut EventContext<'_>, _, _| pointed_at.set_if_changed(ctx, None);
        let go = {
            let film = self.clone();
            move |ctx: &mut EventContext<'_>, at: Offset| {
                let _ = film.focus.request_focus();
                match film.place_at(spread, at.dx.clamp(0.0, spread.end())) {
                    Some(place) => film.deck.go(ctx, place),
                    None => Ok(()),
                }
            }
        };
        let (tap, start, update) = (go.clone(), go.clone(), go);
        let strip = CustomPaint::new()
            .painter(Cells {
                film: self.clone(),
                spread,
                pointed,
                inks,
            })
            .size(Size::new(spread.width, FILM));
        MouseRegion::new().on_exit(leave).child(
            Listener::new().on_pointer_hover(hover).child(
                GestureDetector::new()
                    .on_tap_up(move |ctx, details: TapUpDetails| tap(ctx, details.local_position))
                    .drag(
                        DragSlot::horizontal()
                            .on_start(move |ctx, details| start(ctx, details.local_position))
                            .on_update(move |ctx, details| update(ctx, details.local_position)),
                    )
                    .child(RepaintBoundary::new().child(strip)),
            ),
        )
    }

    /// The place that is drawn at `x`: before a step on its left half, after it on the right one.
    fn place_at(&self, spread: Spread, x: f64) -> Option<Place> {
        let (row, is_right) = spread.cell_at(x)?;
        let step = self.reel.step(row)?;
        let mut sides = self.deck.steps()[step].sides();
        let side = if is_right { sides.last() } else { sides.next() };
        Some(Place { step, side: side? })
    }
}

impl StatelessView for Film {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let inks = Inks::of(&Theme::of(ctx).color_scheme);
        let pointed = self.pointed.get(ctx);
        let film = self.clone();
        let strip = LayoutBuilder::new(move |_ctx, room| {
            film.strip(Spread::new(room.max_width, film.reel.len()), inks, pointed)
        });
        let told = self.step().map(|step| {
            let side = self.place.side.name().to_lowercase();
            format!("{side} {}", summary(step))
        });
        let mut semantics = Semantics::new()
            .label("Trace")
            .identifier("film")
            .value(told.unwrap_or_default());
        let step = |place: Place| {
            let deck = self.deck.clone();
            move |ctx: &mut EventContext<'_>| deck.go(ctx, place)
        };
        if let Some(place) = self.beside(Way::Back) {
            semantics = semantics.on_decrement(step(place));
        }
        if let Some(place) = self.beside(Way::On) {
            semantics = semantics.on_increment(step(place));
        }
        if let Some(range) = self.numbers() {
            let film = self.clone();
            semantics = semantics
                .numeric_range(range)
                .on_set_numeric_value(move |ctx, number| {
                    let steps = film.deck.steps();
                    let row = film.reel.rows(|step| as_number(steps[step].seq) <= number);
                    let Some(step) = film.reel.step(row.saturating_sub(1)) else {
                        return Ok(());
                    };
                    let place = film.deck.recording.place(step, Side::Before);
                    film.deck.go(ctx, place)
                });
        }
        let keys = self.clone();
        semantics.child(
            Focus::new(FocusRing::new(strip))
                .focus_node(Rc::clone(&self.focus))
                .on_key_event(move |ctx, event| keys.press(ctx, event)),
        )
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
struct Spread {
    width: f64,
    count: usize,
    /// From one step to the next.
    pitch: f64,
}

impl Spread {
    fn new(width: f64, count: usize) -> Self {
        Self {
            width,
            count,
            pitch: (width / length(count).max(1.0)).min(WIDEST),
        }
    }

    /// The last point that is drawn on.
    fn end(self) -> f64 {
        (self.pitch * length(self.count)).next_down().max(0.0)
    }

    /// The row of the step that is drawn at `x`, and whether `x` is on its right half.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a row that is not there is refused by who asks"
    )]
    fn cell_at(self, x: f64) -> Option<(usize, bool)> {
        let at = x / self.pitch;
        (at.is_finite() && at >= 0.0).then(|| (at as usize, at.fract() >= 0.5))
    }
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
    spread: Spread,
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
            film, spread, inks, ..
        } = self;
        let height = ctx.size().height;
        let Place { step: at, side } = film.place;
        // Many steps on one pixel are one bar, of the one that failed or else took the longest.
        let mut drawn: Option<Bar> = None;
        for row in 0..film.reel.len() {
            let Some(step) = film.reel.step(row) else {
                break;
            };
            let left = length(row) * spread.pitch;
            let ground = |left: f64, width: f64| Rect::from_ltwh(left, 0.0, width.max(1.5), height);
            if step == at {
                let half = spread.pitch / 2.0;
                let of_side = match side {
                    Side::Before => left,
                    Side::After => left + half,
                };
                let whole = ground(left, spread.pitch);
                ctx.canvas().draw_rect(whole, &Paint::fill(inks.chosen));
                let shown = ground(of_side, half);
                ctx.canvas().draw_rect(shown, &Paint::fill(inks.side));
            } else if self.pointed == Some(step) {
                let whole = ground(left, spread.pitch);
                ctx.canvas().draw_rect(whole, &Paint::fill(inks.pointed));
            }
            let bar = Bar::of(&film.deck.steps()[step], left.floor());
            drawn = Some(match drawn {
                Some(last) if last.left < bar.left || spread.pitch >= 1.0 => {
                    last.draw(ctx, spread.pitch, inks);
                    bar
                }
                Some(last) => last.max(bar),
                None => bar,
            });
        }
        if let Some(last) = drawn {
            last.draw(ctx, spread.pitch, inks);
        }
        // Where a step is narrow, the ground under it is not seen between the bars of its neighbours.
        if spread.pitch < CURSOR * 2.0 && film.step().is_some() {
            let left = length(film.reel.row_at(at)) * spread.pitch;
            let left = (left + spread.pitch / 2.0 - CURSOR / 2.0).max(0.0);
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
        let small = |color| TextStyle::new().with_font_size(12.0).with_color(color);
        let pointed = film.pointed.get(ctx);
        let step = pointed.and_then(|step| film.deck.steps().get(step));
        let told = step.or_else(|| film.step()).map(summary);
        // The strip tells of a step itself.
        let told = ExcludeSemantics::new().child(
            Text::new(told.unwrap_or_default())
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis)
                .style(small(colors.on_surface)),
        );
        let mut parts = vec![Expanded::new(told).boxed()];
        for (way, name) in [(Way::Back, "Previous failure"), (Way::On, "Next failure")] {
            let place = film.deck.next_failure(film.place, way);
            let ink = if place.is_some() {
                colors.primary
            } else {
                colors.on_surface_variant
            };
            let mut button = RawButton::new(Text::new(name).style(small(ink))).identifier(name);
            if let Some(place) = place {
                let deck = film.deck.clone();
                button = button.on_pressed(move |ctx| deck.go(ctx, place));
            }
            parts.push(button.boxed());
        }
        Row::new(parts)
            .spacing(12.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
    }
}

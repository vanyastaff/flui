//! The steps of the trace as rows to go to.

use flui::painting::typography::{TextOverflow, TextStyle};
use flui::prelude::*;
use flui::scheduler::PostFrameHandle;
use flui::widgets::{FocusableSliver, ScrollController, SliverFixedExtentList};

use super::Notice;
use super::scrolling::reveal;
use crate::deck::Deck;
use crate::facts::step::{at, took};

/// How high a row is.
const ROW: f64 = 44.0;

/// The pane of the steps.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct StepsPane {
    pub(super) deck: Deck,
}

impl StatelessView for StepsPane {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let deck = self.deck.clone();
        let reads = deck.reads.get(ctx);
        if deck.reel(reads).len() == 0 {
            let nothing = match deck.steps() {
                [] => "The trace holds no step.",
                _ => "Every step of the trace only reads the app. \"Readings\" lists them.",
            };
            return Notice::new(nothing).boxed();
        }
        let step = deck.place.get(ctx).step;
        Rows { deck, reads, step }.boxed()
    }
}

/// The rows of the steps.
#[derive(Debug, Clone, PartialEq, StatefulView)]
struct Rows {
    deck: Deck,
    /// Whether the steps that only read are among them.
    reads: bool,
    /// The step a person is at.
    step: usize,
}

struct RowsState {
    scroll: ScrollController,
    after_frame: Option<PostFrameHandle>,
}

impl StatefulView for Rows {
    type State = RowsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RowsState {
        let state = RowsState {
            scroll: ScrollController::new(),
            after_frame: ctx.post_frame_handle(),
        };
        state.show(self);
        state
    }
}

impl RowsState {
    /// Once the rows are laid out, brings the one a person is at into view.
    fn show(&self, rows: &Rows) {
        let row = rows.deck.reel(rows.reads).row_at(rows.step);
        let scroll = self.scroll.clone();
        if let Some(after_frame) = &self.after_frame {
            // A window that is closing runs no more frames, and has no row to show either.
            let _ = after_frame.schedule(move |_| reveal(&scroll, row, ROW));
        }
    }
}

impl ViewState<Rows> for RowsState {
    fn did_update_view(&mut self, old: &Rows, new: &Rows) {
        if (old.step, old.reads) != (new.step, new.reads) {
            self.show(new);
        }
    }

    fn build(&self, view: &Rows, _ctx: &dyn BuildContext) -> impl IntoView {
        let reel = view.deck.reel(view.reads).clone();
        let (deck, chosen) = (view.deck.clone(), view.step);
        let rows = SliverFixedExtentList::builder(ROW, reel.len(), move |row| {
            let step = reel.step(row)?;
            let row = StepRow {
                deck: deck.clone(),
                step,
                is_chosen: step == chosen,
            };
            Some(row.boxed())
        })
        .semantics_label("Steps");
        Scrollbar::new(
            CustomScrollView::new((FocusableSliver::new(rows).empty_label("Nothing is listed"),))
                .controller(self.scroll.clone()),
        )
    }
}

/// One step: what it was, and under it when it was and how long it took, or why it failed.
#[derive(Clone, PartialEq, StatelessView)]
struct StepRow {
    deck: Deck,
    step: usize,
    is_chosen: bool,
}

impl StatelessView for StepRow {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let place = self.step;
        let step = &self.deck.steps()[place];
        let (ground, ink) = if self.is_chosen {
            (colors.secondary_container, colors.on_secondary_container)
        } else {
            (Color::TRANSPARENT, colors.on_surface)
        };
        let line = |text: &str, size: f64, color: Color| {
            Text::new(text)
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis)
                .style(TextStyle::new().with_font_size(size).with_color(color))
        };
        let when = format!("{}  at {}, {}", step.seq, at(step), took(step));
        let under = match &step.failure {
            Some(why) => {
                let why = why.lines().next().unwrap_or_default();
                line(&format!("{when}: {why}"), 11.0, colors.error)
            }
            None => line(&when, 11.0, colors.on_surface_variant),
        };
        let deck = self.deck.clone();
        ListTile::new()
            .title(line(&step.words, 13.0, ink))
            .subtitle(under)
            .content_padding(EdgeInsets::symmetric(0.0, 12.0))
            .min_vertical_padding(4.0)
            .min_tile_height(ROW)
            .tile_color(ground)
            .selected_tile_color(ground)
            .selectable(true)
            .selected(self.is_chosen)
            .on_tap(move |ctx| {
                let side = deck.place.peek(ctx, |at| at.side)?;
                deck.go(ctx, deck.recording.place(place, side))
            })
    }
}

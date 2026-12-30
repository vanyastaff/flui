//! The rows over the owners' work on the chart of the time line, as they are drawn.

use std::sync::Arc;

use flui::geometry::Rect;
use flui::painting::CustomPaintContext;
use flui::painting::paint::Paint;
use flui::prelude::*;
use flui_driver::protocol::input::InputKind;
use flui_driver::time_line::{Lane, Segment};

use super::work_pane::{Bars, NAMED, draw_bar, timed, write_in};
use crate::facts::frame::bytes;
use crate::tracks::{Answered, Track};
use crate::work::ROW;

/// How much of its row the least memory takes: a line at its foot would read as none.
const LEAST: f64 = 0.2;

impl Bars {
    /// Draws the rows over those of the owners' work; `segments` are the ones on the chart.
    pub(super) fn draw_tracks(&self, ctx: &mut CustomPaintContext<'_>, segments: &[Arc<Segment>]) {
        for track in self.sheet.tracks.rows() {
            let Some(top) = self.sheet.top_of_track(track) else {
                continue;
            };
            match track {
                Track::Input => self.draw_inputs(ctx, top),
                Track::Engine(lane) => self.draw_steps(ctx, top, lane, segments),
                Track::Heap | Track::GpuMemory => self.draw_levels(ctx, top, track),
            }
        }
    }

    /// Draws one bar after another in the row at `top`: `at` answers from when to when each is and
    /// `name` what is written on one of that width. One that would be drawn into the same pixel as
    /// the one before it adds nothing a person could see.
    fn draw_row<T>(
        &self,
        ctx: &mut CustomPaintContext<'_>,
        (top, ink): (f64, Color),
        bars: impl Iterator<Item = T>,
        at: impl Fn(&T) -> (f64, f64),
        name: impl Fn(&T, f64) -> String,
    ) {
        let width = ctx.size().width;
        let mut ended = f64::NEG_INFINITY;
        for bar in bars {
            let (from, to) = at(&bar);
            let left = self.shown.x_of(from);
            let right = self.shown.x_of(to).max(left + 1.0);
            if right < 0.0 || left > width || right <= ended + 0.5 {
                continue;
            }
            ended = right;
            let at = Rect::from_ltrb(left, top + 1.0, right, top + ROW);
            draw_bar(ctx, at, ink);
            if right - left >= NAMED {
                let name = name(&bar, at.width());
                write_in(ctx, &name, at, width, self.inks.on_bar);
            }
        }
    }

    fn draw_steps(
        &self,
        ctx: &mut CustomPaintContext<'_>,
        top: f64,
        lane: Lane,
        segments: &[Arc<Segment>],
    ) {
        let ink = self.inks.of_lane(lane);
        let steps = segments.iter().flat_map(|segment| &segment.steps);
        self.draw_row(
            ctx,
            (top, ink),
            steps.filter(|step| step.lane == lane),
            |step| {
                let began = step.began_us as f64;
                (began, began + step.spent_us as f64)
            },
            |step, width| timed(&step.name, step.spent_us as f64, width),
        );
    }

    /// Draws each input for as long as it waited for its picture.
    fn draw_inputs(&self, ctx: &mut CustomPaintContext<'_>, top: f64) {
        // The places a pointer went by are under the inputs that a person waits on.
        let is_move = |input: &&Answered| input.input.kind == InputKind::PointerMove;
        let inputs = || self.sheet.tracks.inputs().iter();
        let at = |answered: &&Answered| {
            let began = answered.input.began_us as f64;
            (began, began + answered.drawn_us())
        };
        let name = |answered: &&Answered, width| {
            let name = answered.input.kind.name().replace('_', " ");
            timed(&name, answered.drawn_us(), width)
        };
        let ink = (top, self.inks.input);
        self.draw_row(ctx, ink, inputs().filter(is_move), at, name);
        self.draw_row(ctx, ink, inputs().filter(|one| !is_move(one)), at, name);
    }

    /// Draws how much was held, from the least of the recording to the most.
    fn draw_levels(&self, ctx: &mut CustomPaintContext<'_>, top: f64, track: Track) {
        let width = ctx.size().width;
        let levels = self.sheet.tracks.levels(track);
        let held = levels.iter().map(|level| level.bytes);
        let Some((least, most)) = held.clone().min().zip(held.max()) else {
            return;
        };
        let foot = top + ROW;
        let fill = Paint::fill(self.inks.line.with_opacity(0.3));
        let first = levels.partition_point(|level| level.from_us <= self.shown.us_at(0.0));
        let mut drawn = 0.0;
        // The most that was held within the pixels that are drawn next, so that none is missed.
        let mut within = 0;
        for (place, level) in levels.iter().enumerate().skip(first.saturating_sub(1)) {
            let left = self.shown.x_of(level.from_us).max(drawn);
            if left > width {
                break;
            }
            within = within.max(level.bytes);
            let next = levels.get(place + 1);
            let right = next.map_or(width, |next| self.shown.x_of(next.from_us).min(width));
            if right - left < 1.0 && next.is_some() {
                continue;
            }
            let part = (within - least) as f64 / (most - least).max(1) as f64;
            let high = (LEAST + (1.0 - LEAST) * part) * (ROW - 2.0);
            let at = Rect::from_ltrb(left, foot - high, right, foot);
            ctx.canvas().draw_rect(at, &fill);
            (drawn, within) = (right, 0);
        }
        let told = if least == most {
            bytes(most)
        } else {
            format!("{} to {}", bytes(least), bytes(most))
        };
        let at = Rect::from_ltrb(0.0, top, width, foot);
        write_in(ctx, &told, at, width, self.text);
    }
}

//! The rows over the owners' work on the chart of the time line, as they are drawn.

use std::sync::Arc;

use flui::geometry::Rect;
use flui::painting::CustomPaintContext;
use flui::painting::paint::Paint;
use flui::prelude::*;
use flui_driver::time_line::{Lane, Segment};

use super::work_pane::{Bars, NAMED, draw_bar, timed, write_in};
use crate::facts::frame::bytes;
use crate::tracks::{Memory, Track, bars_drawn};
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
                Track::Memory(memory) => self.draw_levels(ctx, top, memory),
            }
        }
    }

    /// Draws one bar after another in the row at `top`, each from its left to its right edge, with
    /// what `name` answers for one of that width written on it.
    fn draw_row<T>(
        &self,
        ctx: &mut CustomPaintContext<'_>,
        (top, ink): (f64, Color),
        bars: impl Iterator<Item = (T, f64, f64)>,
        name: impl Fn(&T, f64) -> String,
    ) {
        let width = ctx.size().width;
        for (bar, left, right) in bars {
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
        let steps = steps.filter(|step| step.lane == lane).map(|step| {
            let began = step.began_us as f64;
            (step, began, began + step.spent_us as f64)
        });
        let steps = bars_drawn(steps, &self.visible_part, ctx.size().width);
        self.draw_row(ctx, (top, ink), steps, |step, width| {
            timed(&step.name, step.spent_us as f64, width)
        });
    }

    /// Draws each input for as long as it waited for its picture.
    fn draw_inputs(&self, ctx: &mut CustomPaintContext<'_>, top: f64) {
        let width = ctx.size().width;
        let inputs = self.sheet.tracks.inputs_drawn(&self.visible_part, width);
        let ink = (top, self.inks.input);
        self.draw_row(ctx, ink, inputs.into_iter(), |answered, width| {
            let name = answered.input.kind.name().replace('_', " ");
            timed(&name, answered.drawn_us(), width)
        });
    }

    /// Draws how much was held, from the least of the recording to the most.
    fn draw_levels(&self, ctx: &mut CustomPaintContext<'_>, top: f64, memory: Memory) {
        let width = ctx.size().width;
        let levels = self.sheet.tracks.levels(memory);
        let held = levels.iter().map(|level| level.bytes);
        let ends = held.clone().min().zip(held.max());
        let Some(((least, most), (_, until_us))) = ends.zip(self.sheet.span_us()) else {
            return;
        };
        let foot = top + ROW;
        let fill = Paint::fill(self.inks.line.with_opacity(0.3));
        let drawn = &self.sheet.tracks;
        for (left, right, level) in drawn.levels_drawn(memory, &self.visible_part, width, until_us)
        {
            let part = (level.bytes - least) as f64 / (most - least).max(1) as f64;
            let high = (LEAST + (1.0 - LEAST) * part) * (ROW - 2.0);
            let at = Rect::from_ltrb(left, foot - high, right, foot);
            ctx.canvas().draw_rect(at, &fill);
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

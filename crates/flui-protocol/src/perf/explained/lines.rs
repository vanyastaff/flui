//! What the frames cost, as lines a model reads: the verdict first, then who took the time.
//!
//! ```text
//! 600 frames (12 to 611) over 10012 ms; a frame may take 16.67 ms (the display's)
//! Each frame: median, 95th percentile, worst
//!   CPU: 6.1, 21.4, 48.03 ms; 41 past 16.67 ms
//!   raster: 1.9, 2.8, 5 ms; none past 16.67 ms
//!   GPU: not told
//! In all: build 2100, layout 1400, paint 210, semantics 40, scene 35, rest 15, raster 1200, GPU 0 ms
//! 3 more runs presented nothing and took 4.2 ms
//! What took the most time of its own:
//!   build Row at src/list.rs:41:9: 1800 ms in 18000 times, 2050 with what it held; the longest 3.1 in frame 88
//! What took the engine the most time:
//!   raster encode: 900 ms in 600 times
//! The slowest frames:
//!   frame 88: build 40, layout 6, paint 1.5, semantics 0.2, scene 0.13, rest 0.2, raster 2.8, GPU 0 ms
//!     build Row at src/list.rs:41:9: 31.2 ms in 300 times, 33 with what it held
//! Read with care:
//!   …
//! ```

use std::fmt::Write as _;

use super::super::short_type_name;
use super::{
    BudgetSource, EngineStage, FrameCost, PerfExplanation, StageTimes, StepCost, WorkCost,
    WorkParts,
};
use crate::timeline::WorkKind;

impl PerfExplanation {
    /// The most bytes [`Self::lines`] takes, whatever its reader has room for.
    pub const MAX_BYTES: usize = 6000;

    /// The explanation as lines, in at most `budget` bytes and [`Self::MAX_BYTES`]: what tells how
    /// far the numbers are good stays, and work and frames that do not fit are left out.
    #[must_use]
    pub fn lines(&self, budget: usize) -> String {
        let budget = budget.min(Self::MAX_BYTES);
        let mut cautions = String::new();
        if !self.cautions.is_empty() {
            cautions.push_str("Read with care:\n");
            for caution in &self.cautions {
                let _ = writeln!(cautions, "  {caution}");
            }
        }
        let mut text = BoundedLines {
            text: String::new(),
            most: budget.saturating_sub(cautions.len() + LEFT_OUT.len()),
            left_out: false,
        };
        self.write(&mut text);
        let BoundedLines {
            mut text, left_out, ..
        } = text;
        if left_out {
            text.push_str(LEFT_OUT);
        }
        text.push_str(&cautions);
        text.truncate(text.floor_char_boundary(budget));
        text
    }

    fn write(&self, text: &mut BoundedLines) {
        let is_one = self.slowest.len() == 1 && self.heaviest.is_empty();
        let budget = format!("{} ms ({})", self.budget_ms, whose(self.budget_from));
        if self.frames == 0 {
            text.line(&format!("No frame was presented; one may take {budget}"));
        } else if is_one {
            text.line(&format!("One frame, which may take {budget}"));
        } else {
            let numbers = self
                .numbers
                .map(|(first, last)| format!(" ({first} to {last})"));
            text.line(&format!(
                "{} frames{} over {} ms; a frame may take {budget}",
                self.frames,
                numbers.unwrap_or_default(),
                self.over_ms
            ));
            text.line("Each frame: median, 95th percentile, worst");
            text.line(&stage("CPU", self.work, self));
            text.line(&stage("raster", self.raster, self));
            text.line(&stage("GPU", self.gpu, self));
            text.line(&format!("In all: {}", parts(&self.parts)));
        }
        if self.presented_nothing > 0 {
            text.line(&format!(
                "{} more {} presented nothing and took {} ms",
                self.presented_nothing,
                if self.presented_nothing == 1 {
                    "run"
                } else {
                    "runs"
                },
                self.presented_nothing_ms
            ));
        }
        if !self.heaviest.is_empty() {
            text.line("What took the most time of its own:");
            for cost in &self.heaviest {
                text.line(&format!("  {}", work(cost)));
            }
            more(self.more_work, "  ", text);
            if self
                .heaviest
                .iter()
                .any(|cost| cost.kind == WorkKind::Build)
            {
                text.line(
                    "  Why each view was built is in `views` of `perf.stop`, which ends the span",
                );
            }
        }
        if !self.steps.is_empty() {
            text.line("What took the engine the most time:");
            for cost in &self.steps {
                text.line(&format!("  {}", step(cost)));
            }
        }
        if !self.slowest.is_empty() && !is_one {
            text.line("The slowest frames:");
        }
        for frame in &self.slowest {
            write_frame(frame, text);
        }
    }
}

/// What stands for the lines there was no room for.
const LEFT_OUT: &str = "… the rest did not fit\n";

/// Lines, until one does not fit: what comes after it would stand out of its place.
struct BoundedLines {
    text: String,
    most: usize,
    left_out: bool,
}

impl BoundedLines {
    fn line(&mut self, line: &str) {
        self.left_out |= self.text.len() + line.len() + 1 > self.most;
        if !self.left_out {
            self.text.push_str(line);
            self.text.push('\n');
        }
    }
}

const fn whose(source: BudgetSource) -> &'static str {
    match source {
        BudgetSource::Asked => "as asked",
        BudgetSource::Display => "the display's",
        BudgetSource::Assumed => "60 a second: the app does not know its display's rate",
    }
}

fn stage(name: &str, times: Option<StageTimes>, whole: &PerfExplanation) -> String {
    let Some(StageTimes {
        frames,
        past_budget,
        ms,
    }) = times
    else {
        return format!("  {name}: not told");
    };
    let past = match past_budget {
        0 => "none".to_owned(),
        past => past.to_string(),
    };
    let of = if frames == whole.frames {
        String::new()
    } else {
        format!(" (of {frames} frames)")
    };
    format!(
        "  {name}: {}, {}, {} ms; {past} past {} ms{of}",
        ms.p50, ms.p95, ms.max, whole.budget_ms
    )
}

fn parts(parts: &WorkParts) -> String {
    format!(
        "build {}, layout {}, paint {}, semantics {}, scene {}, rest {}, raster {}, GPU {} ms",
        parts.build_ms,
        parts.layout_ms,
        parts.paint_ms,
        parts.semantics_ms,
        parts.scene_ms,
        parts.rest_ms,
        parts.raster_ms,
        parts.gpu_ms
    )
}

fn write_frame(frame: &FrameCost, text: &mut BoundedLines) {
    let name = frame.frame.map_or_else(
        || "a frame not counted yet".to_owned(),
        |frame| format!("frame {frame}"),
    );
    text.line(&format!("  {name}: {}", parts(&frame.parts)));
    for cost in &frame.steps {
        text.line(&format!("    {}", step(cost)));
    }
    for cost in &frame.work {
        text.line(&format!("    {}", work(cost)));
    }
    more(frame.more_work, "    ", text);
}

fn more(count: u32, indent: &str, text: &mut BoundedLines) {
    if count > 0 {
        text.line(&format!("{indent}… {count} more"));
    }
}

fn step(cost: &StepCost) -> String {
    let stage = match cost.stage {
        EngineStage::Raster => "raster",
        EngineStage::Gpu => "GPU",
    };
    let times = match cost.times {
        1 => String::new(),
        times => format!(" in {times} times"),
    };
    format!("{stage} {}: {} ms{times}", cost.name, cost.ms)
}

fn work(cost: &WorkCost) -> String {
    let (kind, name) = (cost.kind.name(), short_type_name(&cost.name));
    // A pass over the tree says of what kind it is in its name.
    let mut said = if name.starts_with(kind) {
        name
    } else {
        format!("{kind} {name}")
    };
    if let Some(place) = &cost.created_at {
        let _ = write!(said, " at {place}");
    }
    let _ = write!(said, ": {} ms", cost.own_ms);
    if cost.times > 1 {
        let _ = write!(said, " in {} times", cost.times);
    }
    if cost.with_held_ms > cost.own_ms {
        let _ = write!(said, ", {} with what it held", cost.with_held_ms);
    }
    if cost.times > 1 {
        let _ = write!(said, "; the longest {}", cost.longest_ms);
    }
    if let Some(frame) = cost.longest_frame {
        let _ = write!(said, " in frame {frame}");
    }
    said
}

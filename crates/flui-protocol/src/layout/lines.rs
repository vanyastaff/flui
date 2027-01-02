//! Where an element stands, as lines (ADR-0582): the distance first, then whose doing it is.
//!
//! ```text
//! e9@7f2m at 120,40, 96 × 36 (frame 412)
//! RenderParagraph r33 in RenderDecoratedBox r20: 6 right, 0.5 up
//!   inside its edges by left 22, right 10, top 8, bottom 9
//!   6 right by RenderPadding r31 (padding=left 16 right 4) at src/toolbar.rs:88:13
//!   0.5 up by RenderAlign r32 at src/toolbar.rs:89:17
//!   the letters stand 0.5 below the middle of their lines
//! row in RenderFlex r12: gaps 8, 8, 12; it stands after 2 of them; most are 8
//!   12 between e9@7f2m and e11@7f2m: 8 RenderFlex r12 (spacing=8) at …, 4 RenderPadding r40 (padding=left 4) at …
//! ```

use std::fmt::Write as _;

use super::{Gap, LayoutPart, LayoutReading, RelativePlacement, Spacing};
use crate::geometry::LogicalRect;
use crate::overlay::SourceLocation;
use crate::session::{QualifiedHandle, RunMark};
use crate::tree::ElementRef;

/// What a letter off the middle of its line has to be off by to be told of: half a device pixel at a
/// ratio of 2.
const SEEN: f64 = 0.25;

impl LayoutReading {
    /// The reading as lines, its handles those of the run `run` where the reader talks to more than
    /// one. They take at most about `budget` bytes, gaps left out where more do not fit.
    #[must_use]
    pub fn lines(&self, run: Option<RunMark>, budget: usize) -> String {
        let LogicalRect {
            x,
            y,
            width,
            height,
        } = self.rect;
        let mut text = format!(
            "{} at {x},{y}, {width} × {height} (frame {})\n",
            named(Some(self.element), run),
            self.frame
        );
        match &self.placed {
            Some(relative_placement) => write_placed(relative_placement, &mut text),
            None => text.push_str("nothing in it is drawn, or nothing is drawn around it\n"),
        }
        for (direction, spacing) in [("row", &self.row), ("column", &self.column)] {
            if let Some(spacing) = spacing {
                write_spacing(direction, spacing, (run, budget), &mut text);
            }
        }
        text
    }
}

fn write_placed(placement: &RelativePlacement, text: &mut String) {
    let _ = writeln!(
        text,
        "{} {} in {} {}: {}",
        placement.content.kind,
        placement.content.node,
        placement.against.kind,
        placement.against.node,
        off(placement.right, placement.down).unwrap_or_else(|| "in its centre".to_owned()),
    );
    let insets = placement.insets;
    let _ = writeln!(
        text,
        "  inside its edges by left {}, right {}, top {}, bottom {}",
        insets.left, insets.right, insets.top, insets.bottom
    );
    for shift in &placement.shifts {
        let moved = off(shift.right, shift.down).unwrap_or_else(|| "0".to_owned());
        let _ = writeln!(text, "  {moved} by {}", part(&shift.by));
    }
    if let Some(below) = placement.letters_below.filter(|below| below.abs() >= SEEN) {
        let side = if below > 0.0 { "below" } else { "above" };
        let _ = writeln!(
            text,
            "  the letters stand {} {side} the middle of their lines",
            below.abs()
        );
    }
}

fn write_spacing(
    direction: &str,
    spacing: &Spacing,
    (run, budget): (Option<RunMark>, usize),
    text: &mut String,
) {
    let sizes: Vec<String> = spacing
        .gaps
        .iter()
        .map(|gap| gap.size.to_string())
        .collect();
    let _ = write!(
        text,
        "{direction} in {} {}: gaps {}; it stands after {} of them",
        spacing.parent.kind,
        spacing.parent.node,
        sizes.join(", "),
        spacing.at
    );
    if let Some(usual) = spacing.usual.filter(|_| spacing.odd().next().is_some()) {
        let _ = write!(text, "; most are {usual}");
    }
    text.push('\n');
    // Where all are alike, one says how each is made.
    let alike = spacing
        .gaps
        .first()
        .filter(|_| spacing.odd().next().is_none());
    let apart: Vec<&Gap> = spacing.odd().map(|(_, gap)| gap).chain(alike).collect();
    for (written, gap) in apart.iter().enumerate() {
        let before = text.len();
        write_gap(gap, run, text);
        if text.len() > budget {
            text.truncate(before);
            let _ = writeln!(text, "  … {} more gaps", apart.len() - written);
            return;
        }
    }
}

fn write_gap(gap: &Gap, run: Option<RunMark>, text: &mut String) {
    let parts: Vec<String> = gap
        .parts
        .iter()
        .map(|kept| format!("{} {}", kept.size, part(&kept.by)))
        .collect();
    let _ = writeln!(
        text,
        "  {} between {} and {}: {}",
        gap.size,
        named(gap.after, run),
        named(gap.before, run),
        if parts.is_empty() {
            "nothing".to_owned()
        } else {
            parts.join(", ")
        }
    );
}

/// `right` and `down` in words; `None` where both are nothing.
fn off(right: f64, down: f64) -> Option<String> {
    let across = (right != 0.0).then(|| {
        let side = if right > 0.0 { "right" } else { "left" };
        format!("{} {side}", right.abs())
    });
    let along = (down != 0.0).then(|| {
        let side = if down > 0.0 { "down" } else { "up" };
        format!("{} {side}", down.abs())
    });
    let words: Vec<String> = across.into_iter().chain(along).collect();
    (!words.is_empty()).then(|| words.join(", "))
}

/// The handle of `element`, as the next call takes it.
fn named(element: Option<ElementRef>, run: Option<RunMark>) -> String {
    element.map_or_else(
        || "one with no element".to_owned(),
        |ElementRef { element, .. }| match run {
            Some(run) => QualifiedHandle::new(element, run).to_string(),
            None => element.to_string(),
        },
    )
}

fn part(part: &LayoutPart) -> String {
    let mut text = format!("{} {}", part.kind, part.node);
    if !part.set.is_empty() {
        let _ = write!(text, " ({})", part.set);
    }
    if let Some(SourceLocation {
        file, line, column, ..
    }) = &part.made_at
    {
        let _ = write!(text, " at {file}:{line}:{column}");
    }
    text
}

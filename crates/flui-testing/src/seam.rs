//! The seams of a frame and where two records of them part (ADR-0406 §1, §2): the vocabulary a
//! [`FrameCapture`](crate::frame::FrameCapture) is compared in, below both the frame that takes
//! a capture and the scenario errors that report a parting, which `flui_testing::frame`
//! re-exports.

use std::fmt;

/// A place in a frame where one layer hands its result to the next (ADR-0406 §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Seam {
    /// The element tree `flui-view` built from the views an application wrote.
    Build,
    /// Each render object as the element that owns it configured it.
    Configuration,
    /// The constraints, size and offset of each render object.
    Layout,
    /// What each repaint boundary painted, in its own coordinates.
    Paint,
    /// The semantics tree.
    Semantics,
    /// The scene the window was handed: its layers and its commands placed in the window.
    Scene,
    /// What the engine recorded to draw the scene whole.
    Raster,
    /// The image the window's renderer keeps.
    Pixels,
}

impl Seam {
    /// Every seam, in the order a frame computes them.
    pub const ALL: [Self; 8] = [
        Self::Build,
        Self::Configuration,
        Self::Layout,
        Self::Paint,
        Self::Semantics,
        Self::Scene,
        Self::Raster,
        Self::Pixels,
    ];

    /// The seams this one is computed from.
    #[must_use]
    pub const fn reads(self) -> &'static [Self] {
        match self {
            Self::Build => &[],
            Self::Configuration => &[Self::Build],
            Self::Layout => &[Self::Configuration],
            Self::Paint | Self::Semantics => &[Self::Configuration, Self::Layout],
            Self::Scene => &[Self::Paint, Self::Layout],
            Self::Raster => &[Self::Scene],
            Self::Pixels => &[Self::Raster],
        }
    }

    /// The seam's name in lower case, as a capture's text names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Configuration => "configuration",
            Self::Layout => "layout",
            Self::Paint => "paint",
            Self::Semantics => "semantics",
            Self::Scene => "scene",
            Self::Raster => "raster",
            Self::Pixels => "pixels",
        }
    }
}

impl fmt::Display for Seam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The first line `ours` and `theirs` differ at, `None` when they are equal.
pub(crate) fn first_difference(seam: Seam, ours: &str, theirs: &str) -> Option<Divergence> {
    if ours == theirs {
        return None;
    }
    let mut our_lines = ours.lines();
    let mut their_lines = theirs.lines();
    let mut line = 0_usize;
    loop {
        line += 1;
        let (our_line, their_line) = (our_lines.next(), their_lines.next());
        if our_line != their_line || our_line.is_none() {
            return Some(Divergence {
                seam,
                line,
                ours: our_line.unwrap_or_default().to_owned(),
                theirs: their_line.unwrap_or_default().to_owned(),
            });
        }
    }
}

/// Where two captures part ([`FrameCapture::divergence`](crate::frame::FrameCapture::divergence)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Divergences {
    /// Each seam whose records differ while the records of the seams it reads do not, in the
    /// order of the frame; empty when the two captures are equal wherever both hold a record.
    pub blamed: Vec<Divergence>,
    /// The seams one capture holds and the other does not, which were not compared.
    pub absent: Vec<Seam>,
}

/// One seam two captures differ at, and the first line of its record that does.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Divergence {
    /// The seam.
    pub seam: Seam,
    /// The line of the record, from 1, which in a record of a tree is the node's place in it.
    pub line: usize,
    /// That line in the capture asked, empty past its last line.
    pub ours: String,
    /// That line in the capture it was compared with, empty past its last line.
    pub theirs: String,
}

impl fmt::Display for Divergence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} line {}:\n  - {}\n  + {}",
            self.seam, self.line, self.ours, self.theirs
        )
    }
}

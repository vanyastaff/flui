//! [`FrameCapture`]: the record of every seam of one frame, and the seam where two captures
//! part (ADR-0406 §1, §2).
//!
//! A frame is computed in steps, each from the ones before it, and a [`Seam`] is where one
//! step hands its result to the next. A record is the text of that result, written by the kit
//! of the layer that computes it, and it states what the frame is, never how it was reached:
//! no id, no address, no dirty flag and no count of work. So two mounts of one view capture
//! alike, and when two captures differ, [`FrameCapture::divergence`] names the first seam that
//! does while everything it was computed from does not: the layer the difference was made in.
//!
//! ```
//! use flui_testing::frame::Seam;
//! use flui_testing::scenario::Tester;
//! use flui_widgets::{Padding, SizedBox};
//!
//! let mut narrow = Tester::mount(Padding::all(4.0).child(SizedBox::new(40.0, 30.0)));
//! let mut wide = Tester::mount(Padding::all(9.0).child(SizedBox::new(40.0, 30.0)));
//! let parted = narrow
//!     .frame()
//!     .capture()
//!     .divergence(&wide.frame().capture())
//!     .expect("both windows are 800 by 600 at scale 1");
//! // The same views were built; the padding's render object was configured otherwise, and
//! // the layout and the paint that differ after it were computed from that.
//! assert_eq!(parted.blamed.len(), 1);
//! assert_eq!(parted.blamed[0].seam, Seam::Configuration);
//! ```

use std::fmt;

use flui_foundation::geometry::{DevicePixelRatio, Size};
use flui_foundation::testing::record::{Kept, Names, Record};
use flui_layer::SceneVersion;
use flui_platform::PlatformWindow as _;
use flui_rendering::testing::record as render_record;

use super::{DrawList, Frame};
use crate::scenario::{Headless, Target};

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

/// What a capture was taken on and at.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CaptureHeader {
    /// The window's size, in logical pixels.
    pub size: Size,
    /// How many device pixels the window draws a logical pixel with; `None` for a window with
    /// no area to draw in.
    pub scale: Option<DevicePixelRatio>,
    /// How many frames the window had presented.
    pub frame: u64,
}

/// The records of one frame, a text a [`Seam`], taken by [`Frame::capture`].
#[derive(Debug, Clone, PartialEq)]
pub struct FrameCapture {
    header: CaptureHeader,
    /// The seams held, in the order of [`Seam::ALL`], and the record of each beside it.
    seams: Vec<Seam>,
    records: Vec<String>,
}

impl FrameCapture {
    /// What the frame was taken on and at.
    #[must_use]
    pub fn taken_on(&self) -> &CaptureHeader {
        &self.header
    }

    /// The seams this capture holds, in the order of the frame.
    #[must_use]
    pub fn seams(&self) -> &[Seam] {
        &self.seams
    }

    /// The record of `seam`, a line a node or a command, each ended by a line feed; `None` for
    /// a seam the capture does not hold.
    #[must_use]
    pub fn record(&self, seam: Seam) -> Option<&str> {
        let held = self.seams.iter().position(|kept| *kept == seam)?;
        Some(&self.records[held])
    }

    /// The seams whose records differ while every seam they read is equal in both: where the
    /// two frames part. A seam only one capture holds is not compared and is listed in
    /// [`Divergences::absent`]; a seam that reads it is held to what that one reads.
    ///
    /// # Errors
    ///
    /// [`NotComparable`] when the two were taken on windows of another size or scale.
    pub fn divergence(&self, other: &Self) -> Result<Divergences, NotComparable> {
        if self.header.size != other.header.size || self.header.scale != other.header.scale {
            return Err(NotComparable {
                ours: (self.header.size, self.header.scale),
                theirs: (other.header.size, other.header.scale),
            });
        }
        let blamed = Seam::ALL
            .into_iter()
            .filter_map(|seam| first_difference(seam, self.record(seam)?, other.record(seam)?))
            .filter(|parted| !self.reads_a_difference(other, parted.seam))
            .collect::<Vec<Divergence>>();
        let absent = Seam::ALL
            .into_iter()
            .filter(|seam| self.record(*seam).is_some() != other.record(*seam).is_some())
            .collect::<Vec<Seam>>();
        Ok(Divergences { blamed, absent })
    }

    /// Whether a seam `seam` is computed from differs between the two, looking through a seam
    /// either lacks to the ones that one reads.
    fn reads_a_difference(&self, other: &Self, seam: Seam) -> bool {
        seam.reads()
            .iter()
            .any(|read| match (self.record(*read), other.record(*read)) {
                (Some(ours), Some(theirs)) => ours != theirs,
                _ => self.reads_a_difference(other, *read),
            })
    }
}

/// The first line `ours` and `theirs` differ at, `None` when they are equal.
fn first_difference(seam: Seam, ours: &str, theirs: &str) -> Option<Divergence> {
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

/// Where two captures part ([`FrameCapture::divergence`]).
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

/// Two captures taken on windows of another size or scale: a record of one says nothing of the
/// other, so they are not compared.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error(
    "a capture of a window of {} at scale {} is not compared with one of {} at scale {}",
    ours.0, shown(ours.1), theirs.0, shown(theirs.1)
)]
#[non_exhaustive]
pub struct NotComparable {
    /// The size and scale of the window the capture asked was taken on.
    pub ours: (Size, Option<DevicePixelRatio>),
    /// Those of the capture it was compared with.
    pub theirs: (Size, Option<DevicePixelRatio>),
}

/// A scale as an error names it.
fn shown(scale: Option<DevicePixelRatio>) -> String {
    scale.map_or_else(|| "none".to_owned(), |scale| scale.get().to_string())
}

/// The fields of a node of the presented scene a record prints: all but a picture's
/// fingerprint, which holds across one build only and whose commands the record prints in
/// full. A leader's or a follower's `link` is an identity the process minted.
const SCENE: Kept<'static> = Kept::kind()
    .fields(Names::Except(&["content"]))
    .minted(&["link"]);

/// The `Scene` record: the layers of `version` by depth, each with its fields, then every
/// command of the scene in paint order, placed in the window.
fn scene_record(version: &SceneVersion) -> String {
    let mut record = Record::new();
    record.line(0, format_args!("layers"));
    record.tree(1, version, SCENE);
    record.line(0, format_args!("commands"));
    for command in &DrawList::of_scene(Some(version), |_| true) {
        render_record::write_command(&mut record, 1, command.command());
    }
    record.finish()
}

impl<S> Frame<'_, S>
where
    Headless<S>: Target,
{
    /// The record of every seam this frame can read, as the tree stands after the owner turn
    /// that lent the frame: `Build`, `Configuration`, `Layout` and `Paint` from the window's
    /// element tree and pipeline, and `Scene` from the scene it presented last, once it has
    /// presented one. A connection whose test has ended holds no seam.
    #[must_use]
    pub fn capture(&self) -> FrameCapture {
        let mut capture = FrameCapture {
            header: CaptureHeader {
                size: Size::ZERO,
                scale: None,
                frame: 0,
            },
            seams: Vec::new(),
            records: Vec::new(),
        };
        let Some(host) = self.tester.connection().host() else {
            return capture;
        };
        let window = host.window().state();
        capture.header = CaptureHeader {
            size: window.content_size.get(),
            scale: window.metrics.map(|metrics| metrics.scale()),
            frame: host.sink().submits(),
        };
        let mut hold = |seam: Seam, record: String| {
            capture.seams.push(seam);
            capture.records.push(record);
        };
        if let Some(runtime) = host.try_ui_runtime() {
            hold(
                Seam::Build,
                runtime
                    .widgets()
                    .with_element_tree(flui_view::testing::record::build),
            );
        }
        if let Some(pipeline) = self.pipeline() {
            let (configuration, layout, paint) = pipeline.with(|owner| {
                (
                    render_record::configuration(owner),
                    render_record::layout(owner),
                    render_record::paint(owner),
                )
            });
            hold(Seam::Configuration, configuration);
            hold(Seam::Layout, layout);
            hold(Seam::Paint, paint);
        }
        if let Some(version) = host.sink().version() {
            hold(Seam::Scene, scene_record(version));
        }
        capture
    }
}

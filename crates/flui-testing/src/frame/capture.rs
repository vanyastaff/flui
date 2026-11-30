//! [`FrameCapture`]: the record of every seam of one frame, and the seam where two captures
//! part (ADR-0406 §1, §2).
//!
//! A frame is computed in steps, each from the ones before it, and a [`Seam`] is where one
//! step hands its result to the next. A record is the text of that result, written by the kit
//! of the layer that computes it, and it states what the frame is, never how it was reached:
//! no id, no address and no dirty flag. So two mounts of one view capture
//! alike, and when two captures differ, [`FrameCapture::divergence`] names each seam that does
//! while everything it was computed from does not: a layer the difference was made in.
//!
//! A draw command prints as its `Debug`, which one build fixes, so two captures are compared
//! when one build took both.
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

use flui_foundation::geometry::{DevicePixelRatio, Size, WindowMetrics};
use flui_foundation::testing::seam::Record;
use flui_layer::SceneVersion;
use flui_platform::PlatformWindow as _;
use flui_rendering::testing::seam as render_seam;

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

/// The `Scene` record: the layers of `version` by depth, each with its fields, then every
/// command of the scene in paint order, placed in the window.
fn scene_record(version: &SceneVersion) -> String {
    let mut record = Record::new();
    record.line(0, format_args!("layers"));
    record.tree(1, version, render_seam::LAYER);
    record.line(0, format_args!("commands"));
    for command in &DrawList::of_scene(Some(version), |_| true) {
        render_seam::write_command(&mut record, 1, command.command());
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
            scale: window.metrics.map(WindowMetrics::scale),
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
                    .with_element_tree(flui_view::testing::seam::build),
            );
        }
        if let Some(pipeline) = self.pipeline() {
            let (configuration, layout, paint) = pipeline.with(|owner| {
                (
                    render_seam::configuration(owner),
                    render_seam::layout(owner),
                    render_seam::paint(owner),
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

#[cfg(test)]
mod tests {
    use super::{CaptureHeader, Divergence, FrameCapture, Seam};
    use flui_foundation::geometry::{DevicePixelRatio, Size};

    /// A capture holding `records`, on an 800 by 600 window at scale 1.
    fn capture(records: &[(Seam, &str)]) -> FrameCapture {
        FrameCapture {
            header: CaptureHeader {
                size: Size::new(800.0, 600.0),
                scale: Some(DevicePixelRatio::ONE),
                frame: 2,
            },
            seams: records.iter().map(|(seam, _)| *seam).collect::<Vec<Seam>>(),
            records: records
                .iter()
                .map(|(_, record)| (*record).to_owned())
                .collect::<Vec<String>>(),
        }
    }

    fn blamed(ours: &FrameCapture, theirs: &FrameCapture) -> Vec<Seam> {
        let parted = ours.divergence(theirs).expect("one window");
        parted
            .blamed
            .into_iter()
            .map(|parted| parted.seam)
            .collect::<Vec<Seam>>()
    }

    /// A seam is blamed when its record differs and nothing it reads does; a seam that only
    /// one capture holds is listed and not compared, and a reader of it is held to what that
    /// seam reads.
    ///
    /// Fails if a difference computed from another seam's is blamed beside it, if a seam is
    /// blamed across a seam one capture lacks, or if an absent seam is compared as empty.
    #[test]
    fn a_seam_is_blamed_when_nothing_it_reads_differs() {
        let ours = capture(&[
            (Seam::Build, "a\n"),
            (Seam::Configuration, "b\n"),
            (Seam::Layout, "c\n"),
            (Seam::Paint, "d\n"),
            (Seam::Scene, "e\n"),
            (Seam::Pixels, "f\n"),
        ]);
        assert_eq!(blamed(&ours, &ours), []);

        // Layout parts, and with it the paint, the scene and the pixels computed from it.
        let theirs = capture(&[
            (Seam::Build, "a\n"),
            (Seam::Configuration, "b\n"),
            (Seam::Layout, "C\n"),
            (Seam::Paint, "D\n"),
            (Seam::Scene, "E\n"),
            (Seam::Pixels, "F\n"),
        ]);
        assert_eq!(blamed(&ours, &theirs), [Seam::Layout]);
        assert_eq!(
            ours.divergence(&theirs).map(|parted| parted.absent),
            Ok(Vec::new()),
            "both hold the same seams; the raster seam neither holds is absent from neither"
        );

        // A seam that reads a difference is not blamed for its own: the scene differs and was
        // computed from a paint record that does. A seam one capture alone holds is absent.
        let theirs = capture(&[
            (Seam::Build, "a\n"),
            (Seam::Configuration, "b\n"),
            (Seam::Layout, "c\n"),
            (Seam::Paint, "D\n"),
            (Seam::Scene, "E\n"),
            (Seam::Semantics, "s\n"),
        ]);
        let parted = ours.divergence(&theirs).expect("one window");
        assert_eq!(
            parted
                .blamed
                .iter()
                .map(|parted| parted.seam)
                .collect::<Vec<Seam>>(),
            [Seam::Paint]
        );
        assert_eq!(parted.absent, [Seam::Semantics, Seam::Pixels]);

        // The pixels differ and the raster seam between them and the scene is held by neither:
        // the scene they were drawn from differs, so the pixels are not where the frames part.
        let theirs = capture(&[
            (Seam::Build, "a\n"),
            (Seam::Configuration, "b\n"),
            (Seam::Layout, "c\n"),
            (Seam::Paint, "d\n"),
            (Seam::Scene, "E\n"),
            (Seam::Pixels, "F\n"),
        ]);
        assert_eq!(blamed(&ours, &theirs), [Seam::Scene]);
        // With the scene equal, they are.
        let theirs = capture(&[
            (Seam::Build, "a\n"),
            (Seam::Configuration, "b\n"),
            (Seam::Layout, "c\n"),
            (Seam::Paint, "d\n"),
            (Seam::Scene, "e\n"),
            (Seam::Pixels, "F\n"),
        ]);
        assert_eq!(blamed(&ours, &theirs), [Seam::Pixels]);
    }

    /// A divergence quotes the first line that differs, from 1, in each capture, and a line
    /// past the end of the shorter record as empty.
    ///
    /// Fails if the line is counted from 0, if a later difference is quoted, or if a record
    /// that only grew is reported equal.
    #[test]
    fn a_divergence_quotes_the_first_line_that_differs() {
        let ours = capture(&[(Seam::Build, "Root\n  Padding\n  Text\n")]);
        let theirs = capture(&[(Seam::Build, "Root\n  Center\n  Image\n")]);
        let parted = ours.divergence(&theirs).expect("one window");
        assert_eq!(
            parted.blamed,
            [Divergence {
                seam: Seam::Build,
                line: 2,
                ours: "  Padding".to_owned(),
                theirs: "  Center".to_owned(),
            }]
        );
        assert_eq!(
            parted.blamed[0].to_string(),
            "build line 2:\n  -   Padding\n  +   Center"
        );

        let longer = capture(&[(Seam::Build, "Root\n  Padding\n  Text\n    RichText\n")]);
        let parted = ours.divergence(&longer).expect("one window");
        assert_eq!(
            parted.blamed,
            [Divergence {
                seam: Seam::Build,
                line: 4,
                ours: String::new(),
                theirs: "    RichText".to_owned(),
            }]
        );
    }

    /// Every seam a seam reads comes before it in the order of a frame, so a walk of `reads`
    /// ends, and each seam's name is its own.
    #[test]
    fn a_seam_reads_only_seams_before_it() {
        for (place, seam) in Seam::ALL.into_iter().enumerate() {
            for read in seam.reads() {
                let read_place = Seam::ALL.iter().position(|other| other == read);
                assert!(
                    read_place.is_some_and(|read_place| read_place < place),
                    "{seam} reads {read}, which does not come before it"
                );
            }
            assert_eq!(
                Seam::ALL
                    .iter()
                    .filter(|other| other.name() == seam.name())
                    .count(),
                1,
                "{seam}"
            );
        }
    }
}

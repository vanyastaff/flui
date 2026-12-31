//! The golden store: a crate's reference frames as lossless RGBA8 PNGs in one
//! directory, and the `goldens.toml` beside them that names the adapter they
//! were drawn on and the per-channel tolerance measured for it (ADR-0400 §6).
//!
//! ```toml
//! [adapter]
//! name = "llvmpipe (LLVM 20.1.2, 256 bits)"
//! driver_info = "Mesa 25.2.8 (LLVM 20.1.2)"
//! backend = "vulkan"
//! rasterizer_threads = 1
//!
//! [tolerance]
//! max_channel_diff = 0
//!
//! [likeness]
//! beyond = 4
//! drift = 4.0
//! ```
//!
//! A frame drawn on any other adapter is never a match: a software rasteriser's name carries its compiler's version
//! and vector width, and its driver info the driver's version, so a moved
//! rasteriser is told apart from a moved frame. Under a `[likeness]` table it is
//! [`GoldenOutcome::Alike`] or differs, by [`Likeness`] (ADR-0598), and without one
//! [`GoldenOutcome::CannotVerify`]. [`GoldenStore::bless`]
//! refuses such a frame too, so the adapter changes only when somebody takes its
//! `goldens.toml` away or edits it, and blesses every image. The first bless writes
//! that file ([`GoldenStore::open_or_begin`]).

use std::io::{Cursor, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::Deserialize;

use super::diff::{PixelDiff, try_compare_rgba8};
use super::likeness::{Likeness, Room};

/// The file beside the images that names their adapter and tolerance.
const RECORD_FILE: &str = "goldens.toml";

/// What a record begun by a bless holds before its adapter and after it.
const RECORD_HEAD: &str = "\
# The adapter the images in this directory were drawn on. A frame drawn on any
# other one cannot be verified. To move to another adapter, delete this file and
# run `flui test --bless`.
[adapter]
";
const RECORD_TAIL: &str = "
[tolerance]
max_channel_diff = 0
";

/// The largest side a reference image may have; a decode of a larger one is
/// refused before it allocates.
const MAX_SIDE: u32 = 4096;

/// The longest golden name, so a name stays a portable file name with its
/// `.actual.png` suffix.
const MAX_NAME_LEN: usize = 96;

/// The adapter a frame was drawn on, as its renderer reports it.
///
/// For Mesa's lavapipe, `name` reads `llvmpipe (LLVM <version>, <bits> bits)`
/// and `driver_info` `Mesa <version> (LLVM <version>)`: the rasteriser's
/// version, its compiler's version and the vector width it generates code
/// for. `rasterizer_threads` is the thread count the rasteriser was told to
/// use (`LP_NUM_THREADS`), `None` when the run did not fix it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterIdentity {
    name: String,
    driver_info: String,
    backend: String,
    #[serde(default)]
    rasterizer_threads: Option<u32>,
}

impl AdapterIdentity {
    /// An adapter by its reported name, driver info and backend.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        driver_info: impl Into<String>,
        backend: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            driver_info: driver_info.into(),
            backend: backend.into(),
            rasterizer_threads: None,
        }
    }

    /// The rasteriser thread count the run fixed, `None` when it fixed none.
    #[must_use]
    pub fn rasterizer_threads(mut self, threads: Option<u32>) -> Self {
        self.rasterizer_threads = threads;
        self
    }

    /// The adapter's reported name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The driver's reported version string.
    #[must_use]
    pub fn driver_info(&self) -> &str {
        &self.driver_info
    }
}

/// The identity as the body of `goldens.toml`'s `[adapter]` table, so a run
/// on a new canonical adapter prints the lines its record takes.
impl std::fmt::Display for AdapterIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "name = {:?}", self.name)?;
        writeln!(f, "driver_info = {:?}", self.driver_info)?;
        write!(f, "backend = {:?}", self.backend)?;
        match self.rasterizer_threads {
            Some(threads) => write!(f, "\nrasterizer_threads = {threads}"),
            None => Ok(()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    adapter: AdapterIdentity,
    tolerance: Tolerance,
    likeness: Option<Room>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tolerance {
    max_channel_diff: u8,
}

/// One frame to hold against its reference: tightly packed RGBA8, top row
/// first, named by a file stem of `[a-z0-9_]`.
#[derive(Clone, Copy, Debug)]
pub struct GoldenFrame<'a> {
    name: &'a str,
    width: u32,
    height: u32,
    rgba: &'a [u8],
}

impl<'a> GoldenFrame<'a> {
    /// A frame named `name`, `width` x `height` pixels.
    ///
    /// # Errors
    /// [`GoldenError::Name`] for an empty name, one longer than 96 bytes or
    /// one with a byte outside `[a-z0-9_]`; [`GoldenError::FrameSize`] when
    /// `rgba` is not `width * height * 4` bytes or a side is 0 or above 4096.
    pub fn try_new(
        name: &'a str,
        width: u32,
        height: u32,
        rgba: &'a [u8],
    ) -> Result<Self, GoldenError> {
        Self::check_name(name)?;
        let sides_valid = (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height);
        // Both sides are at most 4096, so the byte count fits in u64 and usize.
        let needed = u64::from(width) * u64::from(height) * 4;
        if !sides_valid || rgba.len() as u64 != needed {
            return Err(GoldenError::FrameSize {
                width,
                height,
                len: rgba.len(),
            });
        }
        Ok(Self {
            name,
            width,
            height,
            rgba,
        })
    }

    /// Whether `name` can name a frame: 1 to 96 bytes of `[a-z0-9_]`, so it stays a portable
    /// file stem with its `.actual.png` suffix. A holder checks it before it draws the frame.
    ///
    /// # Errors
    /// [`GoldenError::Name`] for any other name.
    pub fn check_name(name: &str) -> Result<(), GoldenError> {
        let valid = !name.is_empty()
            && name.len() <= MAX_NAME_LEN
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
        if valid {
            Ok(())
        } else {
            Err(GoldenError::Name(name.to_owned()))
        }
    }

    /// The frame's name.
    #[must_use]
    pub const fn name(&self) -> &'a str {
        self.name
    }

    /// Writes the frame as `<name>.actual.png` into `dir`, creating it: the
    /// candidate a reader inspects, or takes as the reference of a new
    /// canonical adapter. Returns the path written.
    ///
    /// # Errors
    /// [`GoldenError::Write`] when the directory or the image cannot be written.
    pub fn write_actual(&self, dir: &Path) -> Result<PathBuf, GoldenError> {
        write_actual(dir, self.name, self.rgba, self.width, self.height)
    }
}

/// A store could not be read, a reference could not be decoded, or a frame
/// could not be written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GoldenError {
    /// `goldens.toml` is missing, unreadable or not the record's shape.
    #[error("the golden record {path} cannot be read: {reason}")]
    Record {
        /// The record's path.
        path: PathBuf,
        /// Why it cannot be read.
        reason: String,
    },
    /// The name is not a file stem of `[a-z0-9_]`, 1 to 96 bytes long.
    #[error("the golden name {0:?} is not 1 to 96 bytes of [a-z0-9_]")]
    Name(String),
    /// The frame's bytes do not match its sides, or a side is out of range.
    #[error("a {width}x{height} golden frame cannot hold {len} bytes (sides 1 to 4096, RGBA8)")]
    FrameSize {
        /// The width given.
        width: u32,
        /// The height given.
        height: u32,
        /// The byte count given.
        len: usize,
    },
    /// A reference image exists and does not decode within the limits.
    #[error("the reference {path} does not decode: {reason}")]
    Reference {
        /// The reference's path.
        path: PathBuf,
        /// Why it does not decode.
        reason: String,
    },
    /// An image could not be written.
    #[error("{path} cannot be written: {reason}")]
    Write {
        /// The path written to.
        path: PathBuf,
        /// Why the write failed.
        reason: String,
    },
}

/// What holding a frame against its reference found.
#[derive(Debug)]
#[non_exhaustive]
pub enum GoldenOutcome {
    /// The frame is within the tolerance of its reference.
    Matches {
        /// The largest per-channel difference found, at most the tolerance.
        max_channel_diff: u8,
    },
    /// [`GoldenStore::bless`] wrote the frame as the new reference.
    Blessed {
        /// The reference written.
        path: PathBuf,
    },
    /// [`GoldenStore::bless`] found the reference already equal to the frame,
    /// byte for byte, and left it.
    Unchanged,
    /// The frame is missing a reference, differs in size, or differs by more
    /// than the tolerance.
    Differs(Box<Mismatch>),
    /// The frame was drawn on an adapter other than the one the record names, and stands no
    /// further from the reference than the record's `[likeness]` leaves it: no defect shows in it,
    /// and it is no proof that the frame is right on the named adapter.
    Alike {
        /// How far it stands from the reference.
        likeness: Likeness,
    },
    /// The frame was drawn on an adapter other than the one the record
    /// names, which says nothing of others, or has no reference to be like.
    CannotVerify {
        /// The adapter the record names.
        named: AdapterIdentity,
        /// The adapter the frame was drawn on.
        run: AdapterIdentity,
    },
}

/// A reference as its file is, and decoded.
#[derive(Debug)]
struct Reference {
    file: Vec<u8>,
    image: image::RgbaImage,
}

/// How a frame differs from its reference.
#[derive(Debug)]
enum Difference {
    Missing,
    Size {
        width: u32,
        height: u32,
    },
    Pixels(PixelDiff),
    /// On an adapter other than the named one.
    Unlike(PixelDiff, Likeness, Room),
}

/// A frame that differs from its reference, with both images kept so the
/// actual, expected and diff images can be written for a reader.
#[derive(Debug)]
pub struct Mismatch {
    name: String,
    reference: PathBuf,
    width: u32,
    height: u32,
    actual: Vec<u8>,
    expected: Option<Reference>,
    difference: Difference,
    tolerance: u8,
}

impl Mismatch {
    /// The frame's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The pixel comparison, when the reference exists and has the frame's size.
    #[must_use]
    pub fn diff(&self) -> Option<&PixelDiff> {
        match &self.difference {
            Difference::Pixels(diff) | Difference::Unlike(diff, ..) => Some(diff),
            Difference::Missing | Difference::Size { .. } => None,
        }
    }

    /// Where the reference is or would be.
    pub(super) fn reference(&self) -> &Path {
        &self.reference
    }

    /// The reference's file as it was compared, `None` where there is none.
    pub(super) fn before(&self) -> Option<&[u8]> {
        self.expected.as_ref().map(|reference| &reference.file[..])
    }

    /// The bytes [`GoldenStore::bless`] writes of the frame, and the PNG that marks what differs.
    ///
    /// # Errors
    ///
    /// Why one of them has no PNG.
    pub(super) fn as_pngs(&self) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
        let difference = self
            .diff()
            .map(|diff| encoded(diff.diff_rgba8(), diff.width(), diff.height()))
            .transpose()?;
        Ok((encoded(&self.actual, self.width, self.height)?, difference))
    }

    /// Writes `<name>.actual.png`, and where a reference exists
    /// `<name>.expected.png`, and where both have one size `<name>.diff.png`
    /// (mismatched pixels magenta over the reference's dimmed luma) into
    /// `dir`, creating it. Returns the paths written.
    ///
    /// # Errors
    /// [`GoldenError::Write`] for the first image that cannot be written.
    pub fn write_images(&self, dir: &Path) -> Result<Vec<PathBuf>, GoldenError> {
        let mut written = Vec::with_capacity(3);
        written.push(write_actual(
            dir,
            &self.name,
            &self.actual,
            self.width,
            self.height,
        )?);
        if let Some(Reference { image, .. }) = &self.expected {
            let path = dir.join(format!("{}.expected.png", self.name));
            write_png(&path, image.as_raw(), image.width(), image.height())?;
            written.push(path);
        }
        if let Some(diff) = self.diff() {
            let path = dir.join(format!("{}.diff.png", self.name));
            write_png(&path, diff.diff_rgba8(), diff.width(), diff.height())?;
            written.push(path);
        }
        Ok(written)
    }
}

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reference = self.reference.display();
        match &self.difference {
            Difference::Missing => write!(f, "{} has no reference at {reference}", self.name),
            Difference::Size { width, height } => write!(
                f,
                "{} is {}x{}, its reference {reference} is {width}x{height}",
                self.name, self.width, self.height
            ),
            Difference::Pixels(diff) => write!(
                f,
                "{} differs from {reference}: {} of {} pixels beyond {} per channel, \
                 largest channel difference {}",
                self.name,
                diff.mismatched_pixels(),
                u64::from(self.width) * u64::from(self.height),
                self.tolerance,
                diff.max_channel_diff()
            ),
            Difference::Unlike(_, likeness, room) => write!(
                f,
                "{} is not like {reference}, drawn on another adapter: {likeness}, where the \
                 record leaves {} and {:.2}",
                self.name, room.beyond, room.drift
            ),
        }
    }
}

/// A directory of reference frames and the record that names their adapter.
#[derive(Debug)]
pub struct GoldenStore {
    dir: PathBuf,
    /// `goldens.toml` as it was read.
    record: String,
    adapter: AdapterIdentity,
    max_channel_diff: u8,
    likeness: Option<Room>,
}

impl GoldenStore {
    /// Opens the store in `dir`, reading its `goldens.toml`.
    ///
    /// # Errors
    /// [`GoldenError::Record`] when the record is missing, unreadable, or not
    /// an `[adapter]` table and a `[tolerance]` table with the fields above, and at most a
    /// `[likeness]` table whose drift is a number from 0 to 255.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, GoldenError> {
        let dir = dir.into();
        let path = dir.join(RECORD_FILE);
        let record_error = |reason: String| GoldenError::Record {
            path: path.clone(),
            reason,
        };
        let text = std::fs::read_to_string(&path).map_err(|error| {
            record_error(if error.kind() == ErrorKind::NotFound {
                "there is none; `flui test --bless` takes the first goldens and writes it"
                    .to_owned()
            } else {
                error.to_string()
            })
        })?;
        let record =
            toml::from_str::<Record>(&text).map_err(|error| record_error(error.to_string()))?;
        if let Some(refusal) = record.likeness.and_then(Room::refusal) {
            return Err(record_error(refusal));
        }
        Ok(Self {
            dir,
            record: text,
            adapter: record.adapter,
            max_channel_diff: record.tolerance.max_channel_diff,
            likeness: record.likeness,
        })
    }

    /// Opens the store in `dir` as [`Self::open`] does, first writing a `goldens.toml` that
    /// names `adapter`, with no tolerance, when there is none: the references of a crate that
    /// had none are drawn on the adapter of the run that blesses the first.
    ///
    /// The tests of one run may do so at once: each writes the same record, whole.
    ///
    /// # Errors
    /// [`GoldenError::Write`] when the record cannot be written; otherwise as [`Self::open`].
    pub fn open_or_begin(
        dir: impl Into<PathBuf>,
        adapter: &AdapterIdentity,
    ) -> Result<Self, GoldenError> {
        let dir = dir.into();
        let path = dir.join(RECORD_FILE);
        if !path.exists() {
            let write_error = |error: std::io::Error| GoldenError::Write {
                path: path.clone(),
                reason: error.to_string(),
            };
            std::fs::create_dir_all(&dir).map_err(write_error)?;
            // Named for this writer alone, the threads of one test program included.
            static WRITERS: AtomicU32 = AtomicU32::new(0);
            let writer = WRITERS.fetch_add(1, Ordering::Relaxed);
            let staged = dir.join(format!("{RECORD_FILE}.{}.{writer}", std::process::id()));
            let written = std::fs::write(&staged, format!("{RECORD_HEAD}{adapter}\n{RECORD_TAIL}"))
                .and_then(|()| std::fs::rename(&staged, &path));
            if let Err(error) = written {
                // The first failure is the one to tell.
                let _ = std::fs::remove_file(&staged);
                // Another writer's record is as good: Windows may refuse to replace a file that
                // a third one reads.
                if !path.exists() {
                    return Err(write_error(error));
                }
            }
        }
        Self::open(dir)
    }

    /// The adapter the references were drawn on.
    #[must_use]
    pub fn adapter(&self) -> &AdapterIdentity {
        &self.adapter
    }

    /// The largest per-channel difference a matching frame may have.
    #[must_use]
    pub const fn max_channel_diff(&self) -> u8 {
        self.max_channel_diff
    }

    /// The record that names the references' adapter and tolerance.
    #[must_use]
    pub fn record_path(&self) -> PathBuf {
        self.dir.join(RECORD_FILE)
    }

    /// The record's text as this store was opened with it.
    pub(super) fn record_text(&self) -> &str {
        &self.record
    }

    /// Where the reference of the frame named `name` lives.
    #[must_use]
    pub fn reference_path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.png"))
    }

    /// Holds `frame`, drawn on `run`, against its reference: pixel by pixel on the named
    /// adapter, and by [`Likeness`] on another one where the record says how alike.
    ///
    /// # Errors
    /// [`GoldenError::Reference`] when the reference exists and cannot be read
    /// or decoded within 4096 pixels a side.
    pub fn compare(
        &self,
        run: &AdapterIdentity,
        frame: &GoldenFrame<'_>,
    ) -> Result<GoldenOutcome, GoldenError> {
        let room: Option<Room> = if *run == self.adapter {
            None
        } else if self.likeness.is_some() {
            self.likeness
        } else {
            return Ok(self.cannot_verify(run));
        };
        let (reference, expected) = self.read_reference(frame.name)?;
        let mismatch = |expected, difference| {
            GoldenOutcome::Differs(Box::new(Mismatch {
                name: frame.name.to_owned(),
                reference: reference.clone(),
                width: frame.width,
                height: frame.height,
                actual: frame.rgba.to_vec(),
                expected,
                difference,
                tolerance: self.max_channel_diff,
            }))
        };
        let Some(expected) = expected else {
            // Only the named adapter can draw it.
            return Ok(if room.is_some() {
                self.cannot_verify(run)
            } else {
                mismatch(None, Difference::Missing)
            });
        };
        if expected.image.dimensions() != (frame.width, frame.height) {
            let (width, height) = expected.image.dimensions();
            return Ok(mismatch(Some(expected), Difference::Size { width, height }));
        }
        #[expect(
            clippy::expect_used,
            reason = "GoldenFrame::try_new and the dimension check above fix both lengths"
        )]
        let diff = try_compare_rgba8(
            frame.rgba,
            expected.image.as_raw(),
            frame.width,
            frame.height,
            room.map_or(self.max_channel_diff, |room| room.beyond),
        )
        .expect("BUG: GoldenFrame::try_new and the dimension check above fix both lengths");
        if let Some(room) = room {
            #[expect(
                clippy::expect_used,
                reason = "the comparison above took the same buffers"
            )]
            let likeness = Likeness::try_of(
                frame.rgba,
                expected.image.as_raw(),
                frame.width,
                frame.height,
            )
            .expect("BUG: the comparison above took the same buffers");
            return Ok(if likeness.is_within(room) {
                GoldenOutcome::Alike { likeness }
            } else {
                mismatch(Some(expected), Difference::Unlike(diff, likeness, room))
            });
        }
        if diff.mismatched_pixels() == 0 {
            return Ok(GoldenOutcome::Matches {
                max_channel_diff: diff.max_channel_diff(),
            });
        }
        Ok(mismatch(Some(expected), Difference::Pixels(diff)))
    }

    /// Writes `frame`, drawn on `run`, as its reference, unless the reference
    /// already equals it byte for byte. A frame drawn on another adapter is
    /// [`GoldenOutcome::CannotVerify`] and writes nothing. The image is
    /// written beside the reference and renamed over it, so an interrupted
    /// bless leaves the old reference whole.
    ///
    /// # Errors
    /// [`GoldenError::Reference`] as [`Self::compare`]; [`GoldenError::Write`]
    /// when the image cannot be written or renamed into place.
    pub fn bless(
        &self,
        run: &AdapterIdentity,
        frame: &GoldenFrame<'_>,
    ) -> Result<GoldenOutcome, GoldenError> {
        if *run != self.adapter {
            return Ok(self.cannot_verify(run));
        }
        let (path, expected) = self.read_reference(frame.name)?;
        let unchanged = expected.is_some_and(|expected| {
            expected.image.dimensions() == (frame.width, frame.height)
                && expected.image.as_raw() == frame.rgba
        });
        if unchanged {
            return Ok(GoldenOutcome::Unchanged);
        }
        let staged = self.dir.join(format!("{}.png.blessing", frame.name));
        write_png(&staged, frame.rgba, frame.width, frame.height)?;
        std::fs::rename(&staged, &path).map_err(|error| GoldenError::Write {
            path: path.clone(),
            reason: error.to_string(),
        })?;
        Ok(GoldenOutcome::Blessed { path })
    }

    /// That a frame drawn on `run` is not verified by its reference.
    pub(super) fn cannot_verify(&self, run: &AdapterIdentity) -> GoldenOutcome {
        GoldenOutcome::CannotVerify {
            named: self.adapter.clone(),
            run: run.clone(),
        }
    }

    /// The reference's path and what is there, `None` when it does not exist.
    fn read_reference(&self, name: &str) -> Result<(PathBuf, Option<Reference>), GoldenError> {
        let path = self.reference_path(name);
        let reference_error = |reason: String| GoldenError::Reference {
            path: path.clone(),
            reason,
        };
        let file = match std::fs::read(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((path, None)),
            Err(error) => return Err(reference_error(error.to_string())),
        };
        let mut reader = image::ImageReader::new(Cursor::new(&file));
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        reader.limits(limits);
        let image = reader
            .with_guessed_format()
            .map_err(|error| reference_error(error.to_string()))?
            .decode()
            .map_err(|error| reference_error(error.to_string()))?
            .into_rgba8();
        Ok((path, Some(Reference { file, image })))
    }
}

/// `rgba`, `width` x `height` pixels as [`write_png`] takes them, as the bytes of a PNG: those of
/// every reference, blessed or taken by a reader.
fn encoded(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut png = Cursor::new(Vec::new());
    image::write_buffer_with_format(
        &mut png,
        rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|error| error.to_string())?;
    Ok(png.into_inner())
}

/// Writes `rgba`, `width` x `height` tightly packed RGBA8 pixels with the top
/// row first, as a lossless PNG at `path`: a reference, a failure's image, or
/// a picture a document shows.
///
/// # Errors
/// [`GoldenError::FrameSize`] when `rgba` is not `width * height * 4` bytes or a
/// side is 0 or above 4096; [`GoldenError::Write`] when the file cannot be
/// written.
pub fn write_png(path: &Path, rgba: &[u8], width: u32, height: u32) -> Result<(), GoldenError> {
    let sides_valid = (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height);
    // Both sides are at most 4096, so the byte count fits in u64.
    if !sides_valid || rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
        return Err(GoldenError::FrameSize {
            width,
            height,
            len: rgba.len(),
        });
    }
    encoded(rgba, width, height)
        .and_then(|png| std::fs::write(path, png).map_err(|error| error.to_string()))
        .map_err(|reason| GoldenError::Write {
            path: path.to_path_buf(),
            reason,
        })
}

/// Creates `dir` and writes `rgba` as `<name>.actual.png` in it.
fn write_actual(
    dir: &Path,
    name: &str,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<PathBuf, GoldenError> {
    std::fs::create_dir_all(dir).map_err(|error| GoldenError::Write {
        path: dir.to_path_buf(),
        reason: error.to_string(),
    })?;
    let path = dir.join(format!("{name}.actual.png"));
    write_png(&path, rgba, width, height)?;
    Ok(path)
}

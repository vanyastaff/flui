//! Baselines: the PNG files a capture is held to ([`Baselines`]).

mod window;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use flui_foundation::testing::references::{BLESS, Candidate, HoldOutcome, ReferenceRun};
use flui_protocol::window::CaptureSource;
pub use window::{BaselineOptions, Mask};

use super::{Capture, DeviceRect, Image, MASK_COLOR, Tolerance, codec, metric};
use crate::error::{Error, Result};

/// What a baseline is keyed by besides its name: the capture's source, the backend that produced
/// it, and the OS.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct BaselineKey {
    /// Where the pixels came from.
    pub source: CaptureSource,
    /// What produced them: a lane, an app's renderer.
    pub backend: String,
    /// The OS, as Rust names it (`windows`, `linux`, `macos`).
    pub os: String,
}

impl BaselineKey {
    /// The key of `capture`, taken on this OS.
    #[must_use]
    pub fn of(capture: &Capture) -> Self {
        Self {
            source: capture.source(),
            backend: capture.backend().to_owned(),
            os: std::env::consts::OS.to_owned(),
        }
    }

    /// The file stem, `<source>-<backend>-<os>`, each part cut to letters, digits, `_` and `-`.
    #[must_use]
    pub fn stem(&self) -> String {
        format!(
            "{}-{}-{}",
            self.source.name(),
            path_safe(&self.backend),
            path_safe(&self.os)
        )
    }
}

/// `text` with every character but an ASCII letter, digit, `_` and `-` replaced by `_`.
fn path_safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// What a comparison was made in, recorded beside its outcome: environment drift is the main
/// source of flaky baselines Argos and Playwright document.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Environment {
    /// The capture's source.
    pub source: CaptureSource,
    /// What produced the capture.
    pub backend: String,
    /// The OS.
    pub os: String,
    /// Device pixels per logical pixel.
    pub scale: f64,
}

/// How a comparison with a baseline came out.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BaselineStatus {
    /// The capture matched within the tolerance.
    Matched {
        /// The pixels that differed and the tolerance let pass.
        differing: u64,
    },
    /// The run blesses, and the baseline has the capture's pixels already.
    Unchanged,
    /// The run blesses: the capture is the baseline now.
    Blessed {
        /// Whether a baseline was there before.
        replaced: bool,
    },
    /// No baseline.
    Missing,
    /// The baseline has another size.
    SizeDiffers {
        /// The baseline's width and height.
        expected: (u32, u32),
        /// The capture's.
        actual: (u32, u32),
    },
    /// More pixels differed than the tolerance lets pass.
    Differs {
        /// The pixels that differed.
        differing: u64,
        /// The pixels compared.
        compared: u64,
    },
}

/// One comparison with a baseline: which file, how it came out, and in what environment.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Comparison {
    /// The baseline's name.
    pub name: String,
    /// Its file.
    pub baseline: PathBuf,
    /// How it came out.
    pub status: BaselineStatus,
    /// What it was made in.
    pub environment: Environment,
    /// Of one that failed, that the capture waits for `flui test --review`, or why it does not; `None`
    /// where the run names no store for it.
    pub waits: Option<String>,
}

impl Comparison {
    /// Whether the baseline is the capture's: it matched, or the run made it so.
    #[must_use]
    pub fn passed(&self) -> bool {
        match self.status {
            BaselineStatus::Matched { .. }
            | BaselineStatus::Unchanged
            | BaselineStatus::Blessed { .. } => true,
            BaselineStatus::Missing
            | BaselineStatus::SizeDiffers { .. }
            | BaselineStatus::Differs { .. } => false,
        }
    }

    /// The comparison when it passed.
    ///
    /// # Errors
    ///
    /// [`Error::Expectation`] naming the baseline and what came out instead when it did not.
    pub fn into_result(self) -> Result<Self> {
        if self.passed() {
            return Ok(self);
        }
        Err(Error::Expectation {
            expected: format!("the capture to match {}", self.baseline.display()),
            actual: self.to_string(),
        })
    }

    /// How it came out in numbers, and what it was made in.
    fn summary(&self) -> String {
        let said = match self.status {
            BaselineStatus::Matched { differing } => {
                format!("matched ({differing} pixels within the tolerance)")
            }
            BaselineStatus::Unchanged => "the baseline is the capture already".to_owned(),
            BaselineStatus::Blessed { replaced: true } => "the baseline was rewritten".to_owned(),
            BaselineStatus::Blessed { replaced: false } => "the baseline was created".to_owned(),
            BaselineStatus::Missing => "there is no baseline".to_owned(),
            BaselineStatus::SizeDiffers { expected, actual } => format!(
                "the baseline is {} x {} and the capture {} x {}",
                expected.0, expected.1, actual.0, actual.1
            ),
            BaselineStatus::Differs {
                differing,
                compared,
            } => format!("{differing} of {compared} pixels differ"),
        };
        format!(
            "{}: {said} [{} from {} on {} at scale {}]",
            self.name,
            self.environment.source.name(),
            self.environment.backend,
            self.environment.os,
            self.environment.scale
        )
    }
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.summary())?;
        if self.passed() {
            return Ok(());
        }
        write!(
            f,
            "\nIf the capture is right, bless it: `flui test --bless`, or {BLESS}=1."
        )?;
        match &self.waits {
            Some(waits) => write!(f, "\n{waits}"),
            None => Ok(()),
        }
    }
}

/// The baselines under one directory: the PNG a capture is held to, one per source, backend and
/// OS, since GPU and OS rasterization differ between them (kittest documents the sources: MSAA,
/// filtering, float rounding).
///
/// A baseline lives at `<dir>/<name>/<source>-<backend>-<os>.png`. It is a reference as a golden is, and
/// the run's one policy holds for both ([`ReferenceRun`]): `flui test --bless` writes the capture that has
/// other pixels than its baseline, or none, and the test passes; without it a capture that differs, or has no
/// baseline, fails its test, and waits for `flui test --review` where the run names a store. Nothing
/// is written into `dir` by a test that fails. No capture is left unverified: one of a source, a backend
/// or an OS that has no baseline fails, whether the run requires its references or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Baselines {
    dir: PathBuf,
    run: ReferenceRun,
}

impl Baselines {
    /// The baselines under `dir`, held as the environment of this run says. A relative path starts at the
    /// directory the test runs in, its package's.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            run: ReferenceRun::from_env(),
        }
    }

    /// These baselines, held as `run` says.
    #[must_use]
    pub fn held_by(mut self, run: ReferenceRun) -> Self {
        self.run = run;
        self
    }

    /// The directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file of the baseline `name` under `key`.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] for a name that is not one path segment of letters, digits,
    /// `_`, `-` and `.`, starting with neither `.` nor `-`.
    pub fn path(&self, name: &str, key: &BaselineKey) -> Result<PathBuf> {
        check_name(name)?;
        Ok(self.dir.join(name).join(format!("{}.png", key.stem())))
    }

    /// Compare `capture` with the baseline `name`, after painting `masks` over both: see
    /// [`Baselines`] for what it writes.
    ///
    /// # Errors
    ///
    /// As [`Self::path`]; [`Error::Io`] when the baseline cannot be read, or written by a run that blesses;
    /// [`Error::Unreadable`] for a baseline past a bound or not a PNG. A capture that does not
    /// match is an answer, not an error: see [`Comparison::into_result`].
    pub fn compare(
        &self,
        name: &str,
        capture: &Capture,
        masks: &[DeviceRect],
        tolerance: &Tolerance,
    ) -> Result<Comparison> {
        let key = BaselineKey::of(capture);
        let baseline = self.path(name, &key)?;
        let actual = masked(capture.image(), masks);
        // Read once: what a reader takes later is right beside these bytes alone.
        let before = match codec::file(&baseline) {
            Ok(file) => Some(file),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let expected = (before.as_deref())
            .map(|file| {
                codec::decode(file).map_err(|message| Error::unreadable(&baseline, message))
            })
            .transpose()?;

        let mut difference = None;
        let status = if self.run.bless {
            if expected.as_ref() == Some(actual.as_ref()) {
                BaselineStatus::Unchanged
            } else {
                write_png(&baseline, &actual)?;
                BaselineStatus::Blessed {
                    replaced: expected.is_some(),
                }
            }
        } else {
            match expected {
                None => BaselineStatus::Missing,
                Some(expected)
                    if (expected.width(), expected.height())
                        != (actual.width(), actual.height()) =>
                {
                    BaselineStatus::SizeDiffers {
                        expected: (expected.width(), expected.height()),
                        actual: (actual.width(), actual.height()),
                    }
                }
                Some(mut expected) => {
                    mask_in_place(&mut expected, masks);
                    let found = metric::compare_baseline(&expected, &actual, tolerance)?;
                    if let Some(diff) = found.diff {
                        difference = Some(codec::encode(&diff)?);
                        BaselineStatus::Differs {
                            differing: found.differing,
                            compared: found.compared,
                        }
                    } else {
                        BaselineStatus::Matched {
                            differing: found.differing,
                        }
                    }
                }
            }
        };
        let mut comparison = Comparison {
            name: name.to_owned(),
            baseline,
            status,
            environment: Environment {
                source: key.source,
                backend: key.backend,
                os: key.os,
                scale: capture.scale(),
            },
            waits: None,
        };
        // The log is read elsewhere than in this package's directory.
        let reference = std::path::absolute(&comparison.baseline)?;
        let outcome = match comparison.status {
            BaselineStatus::Matched { .. } => HoldOutcome::Matches,
            BaselineStatus::Unchanged => HoldOutcome::Unchanged,
            BaselineStatus::Blessed { .. } => HoldOutcome::Blessed,
            BaselineStatus::Missing
            | BaselineStatus::SizeDiffers { .. }
            | BaselineStatus::Differs { .. } => {
                comparison.waits = self.run.differs(&Candidate {
                    kind: "capture",
                    reference: &reference,
                    before: before.as_deref(),
                    bytes: &codec::encode(&actual)?,
                    difference: difference.as_deref(),
                    summary: &comparison.summary(),
                    depends_on: &[],
                });
                return Ok(comparison);
            }
        };
        self.run.settled(outcome, &reference);
        Ok(comparison)
    }
}

/// `image` with each of `masks` painted [`MASK_COLOR`], borrowed without cloning when `masks` is
/// empty.
fn masked<'a>(image: &'a Image, masks: &[DeviceRect]) -> std::borrow::Cow<'a, Image> {
    if masks.is_empty() {
        return std::borrow::Cow::Borrowed(image);
    }
    let mut image = image.clone();
    mask_in_place(&mut image, masks);
    std::borrow::Cow::Owned(image)
}

/// Paints each of `masks` over `image` in place with [`MASK_COLOR`].
fn mask_in_place(image: &mut Image, masks: &[DeviceRect]) {
    for mask in masks {
        image.fill(*mask, MASK_COLOR);
    }
}

/// Whether `name` is one safe path segment.
fn check_name(name: &str) -> Result<()> {
    let safe = !name.is_empty()
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if safe {
        return Ok(());
    }
    Err(Error::invalid_argument(format!(
        "a baseline's name is one path segment of letters, digits, `_`, `-` and `.`, starting \
         with neither `.` nor `-`: `{name}` is not"
    )))
}

/// Writes `image` over `path` as PNG, its directory made when missing. A write cut short leaves what was
/// there whole.
fn write_png(path: &Path, image: &Image) -> Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let staged = path.with_extension(format!("png.{}.blessing", std::process::id()));
    let written =
        fs::write(&staged, codec::encode(image)?).and_then(|()| fs::rename(&staged, path));
    if written.is_err() {
        // The first failure is the one to tell.
        let _ = fs::remove_file(&staged);
    }
    Ok(written?)
}

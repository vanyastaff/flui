//! A [`FrameCapture`] as a directory of text files (ADR-0406 §2): `header.txt`, which says what
//! the frame was taken on and lists the seams it holds, and one `<seam>.txt` a seam it holds,
//! holding that seam's record as it is. Two captures written under two roots at one path are
//! compared by `diff -r`, a seam a file.
//!
//! The header is one `key=value` line a field, in a fixed order:
//!
//! ```text
//! size=800x600
//! scale=1
//! frame=3
//! seams=build configuration layout paint semantics scene
//! ```
//!
//! A number prints as the shortest text that reads back to the same value, and a window with no
//! area to draw in has `scale=none`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use flui_foundation::geometry::{DevicePixelRatio, Size};

use super::{CaptureHeader, FrameCapture};
use crate::seam::Seam;

/// The name of the file that holds a capture's header.
const HEADER: &str = "header.txt";

/// A capture that could not be written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureWriteError {
    /// The directory holds a file or a directory that is no part of a capture, which writing
    /// would have removed; nothing was removed or written.
    #[error("{} holds {}, which is no part of a capture", .directory.display(), .entry.display())]
    Foreign {
        /// The directory the capture was to be written to.
        directory: PathBuf,
        /// The entry that is no part of a capture.
        entry: PathBuf,
    },
    /// The file system refused an operation on `path`.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The file or directory the operation was on.
        path: PathBuf,
        /// What the file system answered.
        source: io::Error,
    },
}

/// A directory that holds no capture this build wrote.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureReadError {
    /// The header is not one this build writes: a line is missing, out of order or unreadable.
    #[error("{}: line {line}: {reason}", .path.display())]
    Header {
        /// The header file.
        path: PathBuf,
        /// The line, counted from 1.
        line: usize,
        /// What is wrong with it.
        reason: String,
    },
    /// The directory holds an entry the header does not list: a seam file of another capture,
    /// or something that is no part of a capture.
    #[error("{} holds {}, which its header does not list", .directory.display(), .entry.display())]
    Unlisted {
        /// The directory read.
        directory: PathBuf,
        /// The entry the header does not list.
        entry: PathBuf,
    },
    /// The file system refused an operation on `path`, a seam file the header lists and the
    /// directory lacks among them.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The file or directory the operation was on.
        path: PathBuf,
        /// What the file system answered.
        source: io::Error,
    },
}

impl FrameCapture {
    /// Writes the capture to `directory`: its header and one file a seam it holds. A directory
    /// that is missing is created; one that holds a capture already is emptied of it first, so
    /// it holds one capture and nothing of a seam the earlier one held and this one does not.
    ///
    /// # Errors
    ///
    /// [`CaptureWriteError::Foreign`] when the directory holds anything but a header and seam
    /// files, which is left as it was; [`CaptureWriteError::Io`] when the file system refuses.
    pub fn write(&self, directory: &Path) -> Result<(), CaptureWriteError> {
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| CaptureWriteError::Io { path, source }
        };
        let earlier = capture_files(directory)
            .map_err(io(directory))?
            .into_iter()
            .map(|(entry, file)| {
                file.ok_or_else(|| CaptureWriteError::Foreign {
                    directory: directory.to_path_buf(),
                    entry,
                })
            })
            .collect::<Result<Vec<PathBuf>, CaptureWriteError>>()?;
        for file in &earlier {
            fs::remove_file(file).map_err(io(file))?;
        }
        fs::create_dir_all(directory).map_err(io(directory))?;
        let header = directory.join(HEADER);
        fs::write(&header, self.header_text()).map_err(io(&header))?;
        for (seam, record) in self.seams.iter().zip(&self.records) {
            let file = seam_file(directory, *seam);
            fs::write(&file, record).map_err(io(&file))?;
        }
        Ok(())
    }

    /// Reads the capture [`write`](Self::write) left in `directory`: the seams its header lists,
    /// each from its file.
    ///
    /// # Errors
    ///
    /// [`CaptureReadError::Header`] when the header is not one this build writes,
    /// [`CaptureReadError::Unlisted`] when the directory holds an entry the header does not
    /// list, and [`CaptureReadError::Io`] when a file cannot be read, a listed seam's among them.
    pub fn try_read(directory: &Path) -> Result<Self, CaptureReadError> {
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| CaptureReadError::Io { path, source }
        };
        let header_path = directory.join(HEADER);
        let text = fs::read_to_string(&header_path).map_err(io(&header_path))?;
        let (header, seams) =
            parse_header(&text).map_err(|(line, reason)| CaptureReadError::Header {
                path: header_path.clone(),
                line,
                reason,
            })?;
        for (entry, file) in capture_files(directory).map_err(io(directory))? {
            let listed = file.is_some_and(|file| {
                file == header_path || seams.iter().any(|seam| file == seam_file(directory, *seam))
            });
            if !listed {
                return Err(CaptureReadError::Unlisted {
                    directory: directory.to_path_buf(),
                    entry,
                });
            }
        }
        let records = seams
            .iter()
            .map(|seam| {
                let file = seam_file(directory, *seam);
                fs::read_to_string(&file).map_err(io(&file))
            })
            .collect::<Result<Vec<String>, CaptureReadError>>()?;
        Ok(Self {
            header,
            seams,
            records,
        })
    }

    /// The header as [`write`](Self::write) prints it.
    fn header_text(&self) -> String {
        let CaptureHeader { size, scale, frame } = &self.header;
        let scale = scale.map_or_else(|| "none".to_owned(), |scale| scale.get().to_string());
        let seams = self
            .seams
            .iter()
            .map(|seam| seam.name())
            .collect::<Vec<&str>>()
            .join(" ");
        format!(
            "size={}x{}\nscale={scale}\nframe={frame}\nseams={seams}\n",
            size.width, size.height
        )
    }
}

/// The file that holds `seam`'s record in `directory`.
fn seam_file(directory: &Path, seam: Seam) -> PathBuf {
    directory.join(format!("{}.txt", seam.name()))
}

/// Each entry of `directory` beside the capture file it is, `None` for an entry that is no
/// capture's: a directory, or a file named neither for the header nor for a seam. A directory
/// that does not exist holds none.
fn capture_files(directory: &Path) -> io::Result<Vec<(PathBuf, Option<PathBuf>)>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let named = entry.file_name().to_str().is_some_and(|name| {
            name == HEADER
                || Seam::ALL
                    .iter()
                    .any(|seam| name.strip_suffix(".txt") == Some(seam.name()))
        });
        let capture_file = named && entry.file_type()?.is_file();
        files.push((path.clone(), capture_file.then_some(path)));
    }
    Ok(files)
}

/// The header and the seams `text` lists, or the line, counted from 1, that is not one
/// [`FrameCapture::write`] prints, with the reason.
fn parse_header(text: &str) -> Result<(CaptureHeader, Vec<Seam>), (usize, String)> {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line));
    let mut field = |key: &str| {
        let (number, line) = lines
            .next()
            .ok_or_else(|| (text.lines().count() + 1, format!("no `{key}=` line")))?;
        line.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('='))
            .map(|value| (number, value))
            .ok_or_else(|| (number, format!("`{key}=` expected, found `{line}`")))
    };
    let number = |line: usize, text: &str| {
        text.parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| (line, format!("`{text}` is not a finite number")))
    };
    let (line, size) = field("size")?;
    let (width, height) = size
        .split_once('x')
        .ok_or_else(|| (line, format!("`{size}` is not a width by a height")))?;
    let size = Size::new(number(line, width)?, number(line, height)?);
    let (line, scale) = field("scale")?;
    let scale = match scale {
        "none" => None,
        ratio => Some(
            DevicePixelRatio::try_new(number(line, ratio)?)
                .ok_or_else(|| (line, format!("`{ratio}` is not a device pixel ratio")))?,
        ),
    };
    let (line, frame) = field("frame")?;
    let frame = frame
        .parse::<u64>()
        .map_err(|_| (line, format!("`{frame}` is not a count of frames")))?;
    let (line, listed) = field("seams")?;
    let mut seams = Vec::new();
    for name in listed.split(' ').filter(|name| !name.is_empty()) {
        let seam = Seam::ALL
            .into_iter()
            .find(|seam| seam.name() == name)
            .ok_or_else(|| (line, format!("`{name}` is no seam")))?;
        // `write` lists the seams in the order of the frame, each once.
        if seams.last().is_some_and(|last: &Seam| {
            Seam::ALL.iter().position(|kept| kept == last)
                >= Seam::ALL.iter().position(|kept| *kept == seam)
        }) {
            return Err((line, format!("`{name}` is out of the frame's order")));
        }
        seams.push(seam);
    }
    if let Some((line, extra)) = lines.next() {
        return Err((line, format!("`{extra}` follows the seams")));
    }
    Ok((CaptureHeader { size, scale, frame }, seams))
}

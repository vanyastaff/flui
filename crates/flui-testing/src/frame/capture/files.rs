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
//! platform=unknown
//! settled=true
//! step=4
//! frame=3
//! renderer=absent
//! seams=build configuration layout paint semantics scene
//! ```
//!
//! A number prints as the shortest text that reads back to the same value, and a window with no
//! area to draw in has `scale=none`. A header is read only in that form: one that holds a
//! number written otherwise (`+3`, `1e0`, `800.0`) is no header this build wrote.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use flui_foundation::geometry::{DevicePixelRatio, Size};
use flui_platform::TargetPlatform;

use flui_protocol::client::FrameCaptureWrite;

use super::CapturedImage;
use super::{CaptureHeader, CapturedRenderer, FrameCapture, one_line};
use crate::scenario::Headless;
use crate::seam::Seam;

/// The name of the file that holds a capture's header.
const HEADER: &str = "header.txt";

/// A capture that could not be written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureWriteError {
    /// The directory holds an entry that is no part of a capture: one its header does not list,
    /// a header in another form, or a file with a seam's name and no header beside it; nothing
    /// was removed or written.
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
    /// The header is not a regular file: a link, a directory or a pipe, which no capture's
    /// header is, and whose reading could follow it elsewhere or wait for a writer.
    #[error("{} is not a file", .path.display())]
    HeaderNotFile {
        /// The header's path.
        path: PathBuf,
    },
    /// The file system refused an operation on `path`: the directory could not be listed, or
    /// the header or a seam file it lists could not be read, a file missing among them.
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
    /// that is missing is created; one that holds a capture already, its header and the seam
    /// files that header lists, is emptied of it first, so it holds one capture and nothing of
    /// a seam the earlier one held and this one does not.
    ///
    /// # Errors
    ///
    /// [`CaptureWriteError::Foreign`] when the directory holds anything but a capture: an entry
    /// its header does not list, a header in another form, or files with a seam's name and no
    /// header; the directory is left as it was. [`CaptureWriteError::Io`] when the file system
    /// refuses, which may leave part of either capture. Each file is written whole under another
    /// name and then renamed to its own, so a file of the capture is never cut short: what is
    /// left is a header and some of the seam files it lists, which [`try_read`](Self::try_read)
    /// refuses and the next `write` replaces, and, when the file system also refused to remove
    /// it, the file written under the other name (`.<name>.partial`), which the next `write`
    /// refuses as [`CaptureWriteError::Foreign`].
    pub fn write(&self, directory: &Path) -> Result<(), CaptureWriteError> {
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| CaptureWriteError::Io { path, source }
        };
        let earlier = match held_capture(directory).map_err(io(directory))? {
            DirectoryContents::Capture(files) => files,
            DirectoryContents::Foreign(entry) => {
                return Err(CaptureWriteError::Foreign {
                    directory: directory.to_path_buf(),
                    entry,
                });
            }
        };
        // The seam files before the header, so a removal refused partway leaves a header that
        // lists what is left.
        for file in earlier.iter().rev() {
            fs::remove_file(file).map_err(io(file))?;
        }
        fs::create_dir_all(directory).map_err(io(directory))?;
        // The header before the seam files, so a write refused partway leaves a header that
        // lists a seam whose file is missing.
        let header = directory.join(HEADER);
        write_whole(&header, &header_text(&self.header, &self.seams)).map_err(io(&header))?;
        for (seam, record) in self.seams.iter().zip(&self.records) {
            let file = seam_file(directory, *seam);
            write_whole(&file, record).map_err(io(&file))?;
        }
        Ok(())
    }

    /// Reads the capture [`write`](Self::write) left in `directory`: the seams its header lists,
    /// each from its file.
    ///
    /// # Errors
    ///
    /// [`CaptureReadError::HeaderNotFile`] when the header is not a regular file,
    /// [`CaptureReadError::Header`] when it is not one this build writes,
    /// [`CaptureReadError::Unlisted`] when the directory holds an entry the header does not
    /// list, and [`CaptureReadError::Io`] when the directory cannot be listed or a file cannot
    /// be read: the header, or a seam file the header lists.
    pub fn try_read(directory: &Path) -> Result<Self, CaptureReadError> {
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| CaptureReadError::Io { path, source }
        };
        let header_path = directory.join(HEADER);
        if !fs::symlink_metadata(&header_path)
            .map_err(io(&header_path))?
            .is_file()
        {
            return Err(CaptureReadError::HeaderNotFile { path: header_path });
        }
        let text = fs::read_to_string(&header_path).map_err(io(&header_path))?;
        let (header, seams) =
            parse_header(&text).map_err(|(line, reason)| CaptureReadError::Header {
                path: header_path.clone(),
                line,
                reason,
            })?;
        if let Some(entry) = unlisted(directory, &seams).map_err(io(directory))? {
            return Err(CaptureReadError::Unlisted {
                directory: directory.to_path_buf(),
                entry,
            });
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
}

impl<S> Headless<S> {
    /// Write the window's capture to `directory`, its header naming `step` of the tester's
    /// journal: the connection's answer to [`Connection::write_frame_capture`]. The capture is
    /// of the frame the window presented last, read as it stands: no turn runs the application
    /// first, so writing it runs no code of the application's. A window whose host is gone
    /// has no frame.
    ///
    /// [`Connection::write_frame_capture`]: flui_protocol::client::Connection::write_frame_capture
    pub(crate) fn write_capture(&mut self, step: u64, directory: &Path) -> FrameCaptureWrite {
        if self.host().is_none() {
            return FrameCaptureWrite::NoFrame;
        }
        match self
            .capture(step, CapturedImage::KeptAndRecorded)
            .write(directory)
        {
            Ok(()) => FrameCaptureWrite::Written,
            Err(error) => FrameCaptureWrite::Refused(error.to_string()),
        }
    }
}

/// The header as [`FrameCapture::write`] prints it, for a capture that holds `seams`.
fn header_text(header: &CaptureHeader, seams: &[Seam]) -> String {
    let CaptureHeader {
        size,
        scale,
        platform,
        settled,
        step,
        frame,
        renderer,
    } = header;
    let scale = scale.map_or_else(|| "none".to_owned(), |scale| scale.get().to_string());
    let renderer = match renderer {
        CapturedRenderer::Absent => "absent".to_owned(),
        CapturedRenderer::Drew(adapter) => format!("drew: {adapter}"),
        CapturedRenderer::Refused(reason) => format!("refused: {reason}"),
    };
    let seams = seams
        .iter()
        .map(|seam| seam.name())
        .collect::<Vec<&str>>()
        .join(" ");
    format!(
        "size={}x{}\nscale={scale}\nplatform={platform}\nsettled={settled}\nstep={step}\n\
         frame={frame}\nrenderer={renderer}\nseams={seams}\n",
        size.width, size.height
    )
}

/// Write `contents` to `file` whole: to `.<name>.partial` beside it, then renamed to `file`,
/// so that `file` holds the earlier contents or these, never a part. The partial file is
/// removed when the write or the rename fails.
fn write_whole(file: &Path, contents: &str) -> io::Result<()> {
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .expect("BUG: a capture's files are named by this module, in UTF-8");
    let partial = file.with_file_name(format!(".{name}.partial"));
    let written = fs::write(&partial, contents).and_then(|()| fs::rename(&partial, file));
    if written.is_err() {
        // The error returned is the write's; a partial file left behind is refused as foreign
        // by the next `write`.
        let _ = fs::remove_file(&partial);
    }
    written
}

/// The file that holds `seam`'s record in `directory`.
fn seam_file(directory: &Path, seam: Seam) -> PathBuf {
    directory.join(format!("{}.txt", seam.name()))
}

/// What a directory [`FrameCapture::write`] is asked to write to holds.
enum DirectoryContents {
    /// A capture, its header first and then the seam files the header lists that exist; none
    /// for an empty or missing directory.
    Capture(Vec<PathBuf>),
    /// An entry that is no part of a capture.
    Foreign(PathBuf),
}

/// What `directory` holds: the capture its header lists, or the first entry, by name, that is
/// no part of one. A header in another form makes the header itself that entry, and files with
/// no header make the first of them that entry.
fn held_capture(directory: &Path) -> io::Result<DirectoryContents> {
    let entries = entries(directory)?;
    let Some(first) = entries.first() else {
        return Ok(DirectoryContents::Capture(Vec::new()));
    };
    let header = directory.join(HEADER);
    if !entries.contains(&header) {
        return Ok(DirectoryContents::Foreign(first.clone()));
    }
    if !fs::symlink_metadata(&header)?.is_file() {
        return Ok(DirectoryContents::Foreign(header));
    }
    let Ok((_, seams)) = parse_header(&fs::read_to_string(&header)?) else {
        return Ok(DirectoryContents::Foreign(header));
    };
    if let Some(entry) = unlisted(directory, &seams)? {
        return Ok(DirectoryContents::Foreign(entry));
    }
    let listed = seams.iter().map(|seam| seam_file(directory, *seam));
    Ok(DirectoryContents::Capture(
        std::iter::once(header)
            .chain(listed.filter(|file| entries.contains(file)))
            .collect::<Vec<PathBuf>>(),
    ))
}

/// The first entry of `directory`, by name, that is not a file a header listing `seams` lists:
/// the header and one file a seam. A directory that does not exist holds none.
fn unlisted(directory: &Path, seams: &[Seam]) -> io::Result<Option<PathBuf>> {
    let header = directory.join(HEADER);
    for entry in entries(directory)? {
        let listed = entry == header
            || seams
                .iter()
                .any(|seam| entry == seam_file(directory, *seam));
        if !listed || !fs::symlink_metadata(&entry)?.is_file() {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

/// The entries of `directory`, sorted by name; none for a directory that does not exist.
fn entries(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let listing = match fs::read_dir(directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut entries = listing
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<PathBuf>>>()?;
    entries.sort_unstable();
    Ok(entries)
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
    let length = |line: usize, text: &str| {
        let value = number(line, text)?;
        if value >= 0.0 {
            Ok(value)
        } else {
            Err((line, format!("`{text}` is not a length")))
        }
    };
    let (line, size) = field("size")?;
    let (width, height) = size
        .split_once('x')
        .ok_or_else(|| (line, format!("`{size}` is not a width by a height")))?;
    let size = Size::new(length(line, width)?, length(line, height)?);
    let (line, scale) = field("scale")?;
    let scale = match scale {
        "none" => None,
        ratio => Some(
            DevicePixelRatio::try_new(number(line, ratio)?)
                .ok_or_else(|| (line, format!("`{ratio}` is not a device pixel ratio")))?,
        ),
    };
    let (line, platform) = field("platform")?;
    let platform = TargetPlatform::from_name(platform)
        .ok_or_else(|| (line, format!("`{platform}` is no platform")))?;
    let (line, settled) = field("settled")?;
    let settled = settled
        .parse::<bool>()
        .map_err(|_| (line, format!("`{settled}` is neither `true` nor `false`")))?;
    let (line, step) = field("step")?;
    let step = step
        .parse::<u64>()
        .map_err(|_| (line, format!("`{step}` is not a step of a journal")))?;
    let (line, frame) = field("frame")?;
    let frame = frame
        .parse::<u64>()
        .map_err(|_| (line, format!("`{frame}` is not a count of frames")))?;
    let (line, renderer) = field("renderer")?;
    let renderer = if renderer == "absent" {
        CapturedRenderer::Absent
    } else if let Some(adapter) = renderer.strip_prefix("drew: ") {
        CapturedRenderer::Drew(one_line(adapter))
    } else if let Some(reason) = renderer.strip_prefix("refused: ") {
        CapturedRenderer::Refused(one_line(reason))
    } else {
        return Err((line, format!("`{renderer}` is no answer of a renderer")));
    };
    let (line, listed) = field("seams")?;
    let mut seams = Vec::new();
    // An empty list holds no seam; any other is the names, a space between two.
    let names = (!listed.is_empty()).then(|| listed.split(' '));
    for name in names.into_iter().flatten() {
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
    let header = CaptureHeader {
        size,
        scale,
        platform,
        settled,
        step,
        frame,
        renderer,
    };
    // A number has more than one text that reads as it (`+3`, `1e0`, `800.0`), and `write`
    // prints one: a header in another is not one this build wrote.
    let written = header_text(&header, &seams);
    if let Some((line, (found, printed))) = text
        .lines()
        .zip(written.lines())
        .enumerate()
        .find(|(_, (found, printed))| found != printed)
    {
        return Err((
            line + 1,
            format!("`{found}` is written `{printed}` by this build"),
        ));
    }
    if let Some(line) = text.split('\n').position(|line| line.ends_with('\r')) {
        return Err((
            line + 1,
            "the line ends in a carriage return, which `write` does not print".to_owned(),
        ));
    }
    if text != written {
        return Err((
            text.lines().count(),
            "no line feed ends the header".to_owned(),
        ));
    }
    Ok((header, seams))
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{DevicePixelRatio, Size};

    use flui_platform::TargetPlatform;

    use super::{CaptureHeader, CapturedRenderer, FrameCapture};

    /// A capture of no seam on a window of `size`, at `scale`.
    fn capture(size: Size, scale: Option<DevicePixelRatio>) -> FrameCapture {
        FrameCapture {
            header: CaptureHeader {
                size,
                scale,
                platform: TargetPlatform::Unknown,
                settled: false,
                step: 0,
                frame: 0,
                renderer: CapturedRenderer::Absent,
            },
            seams: Vec::new(),
            records: Vec::new(),
        }
    }

    /// A fractional size and scale, a window with no area to draw in (no size, no scale) and a
    /// capture of no seam read back as they were written, each in the one form `write` prints.
    ///
    /// Fails if a number is rounded or printed in a form the reader refuses, if `none` is
    /// printed as a number, if a size of 0 is refused, or if an empty list of seams is refused.
    #[test]
    fn every_value_of_a_header_survives_its_text() {
        let rows = [
            (
                Size::new(800.5, 600.25),
                DevicePixelRatio::try_new(1.25),
                "size=800.5x600.25\nscale=1.25",
            ),
            (Size::ZERO, None, "size=0x0\nscale=none"),
        ];
        for (size, scale, printed) in rows {
            let root = tempfile::tempdir().expect("a scratch directory");
            let capture = capture(size, scale);
            capture.write(root.path()).expect("the capture is written");
            assert_eq!(
                std::fs::read_to_string(root.path().join("header.txt")).expect("a header"),
                format!(
                    "{printed}\nplatform=unknown\nsettled=false\nstep=0\nframe=0\nrenderer=absent\nseams=\n"
                )
            );
            assert_eq!(
                FrameCapture::try_read(root.path()).expect("the capture is read back"),
                capture
            );
        }
    }

    /// What a renderer answered reads back as it was written, an empty answer included.
    ///
    /// Fails if a refusal reads back as a drawn frame, or an adapter is lost.
    #[test]
    fn every_answer_of_a_renderer_survives_its_header() {
        for renderer in [
            CapturedRenderer::Drew("llvmpipe (LLVM 20), Mesa 26.1, vulkan".to_owned()),
            CapturedRenderer::Refused("the device was lost".to_owned()),
            CapturedRenderer::Refused(String::new()),
        ] {
            let root = tempfile::tempdir().expect("a scratch directory");
            let mut capture = capture(Size::new(800.0, 600.0), None);
            capture.header.renderer = renderer;
            capture.write(root.path()).expect("the capture is written");
            assert_eq!(
                FrameCapture::try_read(root.path()).expect("the capture is read back"),
                capture
            );
        }
    }

    /// A capture taken on any platform reads back as taken on that platform.
    ///
    /// Fails if a platform the writer prints is refused, or read back as another.
    #[test]
    fn every_platform_survives_its_header() {
        for platform in TargetPlatform::ALL {
            let root = tempfile::tempdir().expect("a scratch directory");
            let mut capture = capture(Size::new(800.0, 600.0), None);
            capture.header.platform = platform;
            capture.write(root.path()).expect("the capture is written");
            assert_eq!(
                FrameCapture::try_read(root.path()).expect("the capture is read back"),
                capture,
                "{platform}"
            );
        }
    }
}

//! A frame capture as a directory of text files (ADR-0406 §2): what `FrameCapture::write` leaves
//! is what `FrameCapture::try_read` reads back, a second capture leaves nothing of the first, and
//! a directory that holds what its header does not list is refused.

use std::fs;
use std::path::Path;

use flui_platform::TargetPlatform;
use flui_testing::frame::{CaptureReadError, CaptureWriteError, FrameCapture, Seam};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{Column, Semantics, SizedBox, Text};

/// A text and an announced box: every seam a headless window holds has a line of it.
fn view() -> BoxedView {
    Column::new((
        Text::new("Hello"),
        Semantics::new()
            .label("stamp")
            .child(SizedBox::new(20.0, 10.0)),
    ))
    .into_view()
    .boxed()
}

/// A capture of [`view`] in a window whose semantics are on, which follows macOS's conventions,
/// so that no field of its header is the one a header without a window holds.
fn observed() -> FrameCapture {
    Tester::mount_in(
        view(),
        TestWindow::new(WindowSpec::new(800, 600).platform(TargetPlatform::MacOS)),
    )
    .frame()
    .capture()
}

/// A capture of [`view`] in a window whose semantics are off: it holds no `Semantics` record.
fn unobserved() -> FrameCapture {
    Tester::mount_unobserved(view(), TestWindow::default())
        .frame()
        .capture()
}

/// The names of the entries of `directory`, sorted.
fn entries(directory: &Path) -> Vec<String> {
    let mut names = fs::read_dir(directory)
        .expect("the directory is readable")
        .map(|entry| {
            entry
                .expect("the entry is readable")
                .file_name()
                .into_string()
                .expect("a capture's file names are UTF-8")
        })
        .collect::<Vec<String>>();
    names.sort_unstable();
    names
}

/// A capture written to a directory that does not exist yet is read back equal, header and
/// records, and the directory holds its header and one file a seam, each record as it is.
///
/// Fails if a record or a header field is changed on the way, or a seam is left out.
#[test]
fn a_capture_survives_its_text() {
    let root = tempfile::tempdir().expect("a scratch directory");
    let directory = root.path().join("step");
    let capture = observed();
    capture.write(&directory).expect("the capture is written");
    let read = FrameCapture::try_read(&directory).expect("the capture is read back");
    assert_eq!(read, capture);
    assert_eq!(
        entries(&directory),
        [
            "build.txt",
            "configuration.txt",
            "header.txt",
            "layout.txt",
            "paint.txt",
            "scene.txt",
            "semantics.txt",
        ]
    );
    assert_eq!(
        fs::read_to_string(directory.join("semantics.txt")).expect("the record is a file"),
        capture.record(Seam::Semantics).expect("semantics are on"),
    );
    let header = fs::read_to_string(directory.join("header.txt")).expect("the header is a file");
    assert_eq!(
        header,
        format!(
            "size=800x600\nscale=1\nplatform=macos\nsettled=true\nstep={}\nframe={}\n\
             renderer=absent\nseams=build configuration layout paint semantics scene\n",
            capture.taken_on().step,
            capture.taken_on().frame
        )
    );
}

/// A capture written over another leaves nothing of a seam the first held and the second does
/// not.
///
/// Fails if `write` adds its files to the earlier ones.
#[test]
fn a_second_run_leaves_nothing_of_the_first() {
    let root = tempfile::tempdir().expect("a scratch directory");
    observed()
        .write(root.path())
        .expect("the first capture is written");
    let second = unobserved();
    second
        .write(root.path())
        .expect("the second capture is written");
    assert!(!root.path().join("semantics.txt").exists());
    assert_eq!(
        FrameCapture::try_read(root.path()).expect("the second capture is read back"),
        second
    );
}

/// A seam file the header does not list, or anything else in the directory, is refused by the
/// reader; and the writer leaves a directory that holds what is no part of a capture as it was.
///
/// Fails if a seam file of another capture is read as this one's, or if `write` removes a file
/// it did not write.
#[test]
fn a_directory_with_an_unlisted_seam_is_refused() {
    let root = tempfile::tempdir().expect("a scratch directory");
    unobserved()
        .write(root.path())
        .expect("the capture is written");
    let stray = root.path().join("semantics.txt");
    fs::write(&stray, "SemanticsNode\n").expect("a stray seam file");
    assert!(
        matches!(
            FrameCapture::try_read(root.path()),
            Err(CaptureReadError::Unlisted { entry, .. }) if entry == stray
        ),
        "a seam file the header does not list"
    );
    fs::remove_file(&stray).expect("the stray file is removed");

    let notes = root.path().join("notes.md");
    fs::write(&notes, "kept").expect("a file of the author's");
    assert!(matches!(
        FrameCapture::try_read(root.path()),
        Err(CaptureReadError::Unlisted { entry, .. }) if entry == notes
    ));
    let before = entries(root.path());
    assert!(matches!(
        observed().write(root.path()),
        Err(CaptureWriteError::Foreign { entry, .. }) if entry == notes
    ));
    assert_eq!(
        entries(root.path()),
        before,
        "a refused write removes nothing"
    );
    assert_eq!(
        fs::read_to_string(&notes).expect("the file is left"),
        "kept"
    );
}

/// An entry is part of a capture when the header lists it and it is a file: a directory with a
/// seam's name, or files with seams' names and no header, are someone else's, and a capture
/// whose listed seam file is missing is not read.
///
/// Fails if `write` removes a file it cannot tell it wrote, if a directory is taken for a seam
/// file, or if a capture missing a seam reads back without it.
#[test]
fn entries_named_like_a_capture_are_not_taken_for_one() {
    let root = tempfile::tempdir().expect("a scratch directory");
    let build = root.path().join("build.txt");
    fs::write(&build, "a log of the author's").expect("a file with a seam's name");
    assert!(matches!(
        observed().write(root.path()),
        Err(CaptureWriteError::Foreign { entry, .. }) if entry == build
    ));
    assert_eq!(
        entries(root.path()),
        ["build.txt"],
        "a refused write removes nothing"
    );

    let root = tempfile::tempdir().expect("a scratch directory");
    unobserved()
        .write(root.path())
        .expect("the capture is written");
    let layout = root.path().join("layout.txt");
    fs::remove_file(&layout).expect("the layout record is removed");
    assert!(
        matches!(
            FrameCapture::try_read(root.path()),
            Err(CaptureReadError::Io { path, .. }) if path == layout
        ),
        "a listed seam whose file is missing"
    );
    fs::create_dir(&layout).expect("a directory with a seam's name");
    assert!(matches!(
        FrameCapture::try_read(root.path()),
        Err(CaptureReadError::Unlisted { entry, .. }) if entry == layout
    ));
    assert!(matches!(
        observed().write(root.path()),
        Err(CaptureWriteError::Foreign { entry, .. }) if entry == layout
    ));
    fs::remove_dir(&layout).expect("the directory is removed");
    let second = observed();
    second
        .write(root.path())
        .expect("a capture missing a seam file is replaced");
    assert_eq!(
        FrameCapture::try_read(root.path()).expect("the second capture is read back"),
        second
    );

    #[cfg(unix)]
    {
        // A link with a seam's name is not the capture's file, whatever it points at.
        let elsewhere = tempfile::tempdir().expect("a scratch directory");
        let target = elsewhere.path().join("scene.txt");
        fs::write(&target, "kept").expect("a file elsewhere");
        let scene = root.path().join("scene.txt");
        fs::remove_file(&scene).expect("the scene record is removed");
        std::os::unix::fs::symlink(&target, &scene).expect("a link with a seam's name");
        assert!(matches!(
            FrameCapture::try_read(root.path()),
            Err(CaptureReadError::Unlisted { entry, .. }) if entry == scene
        ));
        assert!(matches!(
            observed().write(root.path()),
            Err(CaptureWriteError::Foreign { entry, .. }) if entry == scene
        ));
        assert_eq!(
            fs::read_to_string(&target).expect("the target is left"),
            "kept"
        );
        fs::remove_file(&scene).expect("the link is removed");
    }

    // A header that is not a file is no capture's: read through, a link could name another
    // directory's header, and a pipe would wait for a writer.
    let header = root.path().join("header.txt");
    let written = fs::read_to_string(&header).expect("the second capture's header");
    fs::remove_file(&header).expect("the header is removed");
    fs::create_dir(&header).expect("a directory with the header's name");
    assert!(matches!(
        FrameCapture::try_read(root.path()),
        Err(CaptureReadError::HeaderNotFile { path }) if path == header
    ));
    fs::remove_dir(&header).expect("the directory is removed");
    #[cfg(unix)]
    {
        let elsewhere = tempfile::tempdir().expect("a scratch directory");
        let target = elsewhere.path().join("header.txt");
        fs::write(&target, &written).expect("a header elsewhere");
        std::os::unix::fs::symlink(&target, &header).expect("a link with the header's name");
        assert!(matches!(
            FrameCapture::try_read(root.path()),
            Err(CaptureReadError::HeaderNotFile { path }) if path == header
        ));
        fs::remove_file(&header).expect("the link is removed");
    }
    drop(written);

    let missing = root.path().join("missing");
    assert!(matches!(
        FrameCapture::try_read(&missing),
        Err(CaptureReadError::Io { path, .. }) if path == missing.join("header.txt")
    ));
}

/// A header this build does not write is refused at its line: a field out of order, a number
/// that is not one or is out of its range, a number written in another form, a platform or a
/// state this build does not name, a seam that is none, repeated or out of the frame's order, a
/// line after the seams.
///
/// Fails if a reader takes a header in another form for this one, which would compare a capture
/// with a misread one.
#[test]
fn a_header_in_another_form_is_refused_at_its_line() {
    const READ: &str = "size=800x600\nscale=1\nplatform=linux\nsettled=false\nstep=2\nframe=1\n\
                        renderer=absent\n\
                        seams=build\n";
    let root = tempfile::tempdir().expect("a scratch directory");
    fs::write(root.path().join("header.txt"), READ).expect("a header");
    fs::write(root.path().join("build.txt"), "").expect("a seam file");
    let read = FrameCapture::try_read(root.path()).expect("the unchanged header is read");
    assert_eq!(read.taken_on().platform, TargetPlatform::Linux);
    assert!(!read.taken_on().settled);
    assert_eq!(read.taken_on().step, 2);
    // Each row changes one text of the header the test reads above, and names the line refused.
    let rows = [
        ("size=800x600\nscale=1", "scale=1\nsize=800x600", 1),
        ("scale=1\n", "scale=wide\n", 2),
        ("frame=1", "frame=-1", 6),
        ("seams=build", "seams=layout build", 8),
        ("seams=build\n", "seams=build\nextra=2\n", 9),
        ("seams=build\n", "", 8),
        ("size=800x600", "size=800", 1),
        ("size=800x600", "size=infx600", 1),
        ("size=800x600", "size=-5x600", 1),
        ("size=800x600", "size=800.0x600", 1),
        ("scale=1\n", "scale=0\n", 2),
        ("scale=1\n", "scale=1e0\n", 2),
        ("linux", "Linux", 3),
        ("settled=false", "settled=no", 4),
        ("step=2", "step=-2", 5),
        ("step=2", "step=+2", 5),
        ("frame=1", "frame=+1", 6),
        ("seams=build", "seams=build build", 8),
        ("seams=build", "seams=glyphs", 8),
        ("seams=build", "seams=build ", 8),
        ("seams=build\n", "seams=build", 8),
        ("renderer=absent", "renderer=gone", 7),
        ("renderer=absent", "renderer=drew: a  b", 7),
        ("renderer=absent\n", "", 7),
        ("platform=linux\n", "", 3),
        ("settled=false\n", "", 4),
        ("step=2\n", "", 5),
    ];
    let crlf = READ.replace('\n', "\r\n");
    let rows = rows
        .into_iter()
        .map(|(from, to, refused_at)| (READ.replacen(from, to, 1), refused_at))
        .chain([(crlf, 1)]);
    for (header, refused_at) in rows {
        let root = tempfile::tempdir().expect("a scratch directory");
        let header_path = root.path().join("header.txt");
        fs::write(&header_path, &header).expect("a header");
        fs::write(root.path().join("build.txt"), "").expect("a seam file");
        let read = FrameCapture::try_read(root.path());
        assert!(
            matches!(read, Err(CaptureReadError::Header { line, .. }) if line == refused_at),
            "{header:?}: {read:?}"
        );
        // A header this build did not write says the directory is no capture of its own, so a
        // write leaves it as it was.
        let before = entries(root.path());
        assert!(
            matches!(
                unobserved().write(root.path()),
                Err(CaptureWriteError::Foreign { entry, .. }) if entry == header_path
            ),
            "{header:?}"
        );
        assert_eq!(entries(root.path()), before, "{header:?}");
    }
}

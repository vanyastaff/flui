//! `pixels::GoldenStore` holds a frame against its reference only on the
//! adapter its `goldens.toml` names, within the tolerance the record states,
//! blesses only there, and writes the actual, expected and diff images of a
//! frame that differs (ADR-0400 §6).

use std::path::Path;

use flui_painting::pixels::{
    AdapterIdentity, GoldenError, GoldenFrame, GoldenOutcome, GoldenStore, try_compare_rgba8,
    write_png,
};

const SIDE: u32 = 4;

fn canonical() -> AdapterIdentity {
    AdapterIdentity::new(
        "llvmpipe (LLVM 20.1.2, 256 bits)",
        "Mesa 25.2.8 (LLVM 20.1.2)",
        "vulkan",
    )
    .rasterizer_threads(Some(1))
}

/// A store in `dir` naming [`canonical`] with `tolerance`.
fn store_in(dir: &Path, tolerance: u8) -> GoldenStore {
    std::fs::write(
        dir.join("goldens.toml"),
        format!(
            "[adapter]\nname = \"llvmpipe (LLVM 20.1.2, 256 bits)\"\n\
             driver_info = \"Mesa 25.2.8 (LLVM 20.1.2)\"\nbackend = \"vulkan\"\n\
             rasterizer_threads = 1\n\n[tolerance]\nmax_channel_diff = {tolerance}\n"
        ),
    )
    .expect("the scratch record is written");
    GoldenStore::open(dir).expect("the scratch record opens")
}

/// A `SIDE` x `SIDE` frame whose pixel `i` is `[i * 10, 200 - i * 10, 64, 255]`.
fn pixels() -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|index| {
            let step = u8::try_from(index * 10).expect("16 pixels stay below 256");
            [step, 200 - step, 64, 255]
        })
        .collect()
}

fn frame<'a>(name: &'a str, rgba: &'a [u8]) -> GoldenFrame<'a> {
    GoldenFrame::try_new(name, SIDE, SIDE, rgba).expect("a valid frame")
}

fn blessed(store: &GoldenStore, name: &str, rgba: &[u8]) {
    let outcome = store
        .bless(&canonical(), &frame(name, rgba))
        .expect("the bless writes");
    assert!(
        matches!(outcome, GoldenOutcome::Blessed { .. }),
        "{outcome:?}"
    );
}

/// Pixel 5's green channel moved by `by`.
fn moved(by: u8) -> Vec<u8> {
    let mut rgba = pixels();
    rgba[5 * 4 + 1] += by;
    rgba
}

#[test]
pub(crate) fn a_frame_within_the_tolerance_matches_and_one_beyond_differs() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 1);
    blessed(&store, "cards", &pixels());

    let same = store
        .compare(&canonical(), &frame("cards", &pixels()))
        .expect("compares");
    assert!(
        matches!(
            same,
            GoldenOutcome::Matches {
                max_channel_diff: 0
            }
        ),
        "{same:?}"
    );
    let one = moved(1);
    let within = store
        .compare(&canonical(), &frame("cards", &one))
        .expect("compares");
    assert!(
        matches!(
            within,
            GoldenOutcome::Matches {
                max_channel_diff: 1
            }
        ),
        "{within:?}"
    );
    let two = moved(2);
    let GoldenOutcome::Differs(mismatch) = store
        .compare(&canonical(), &frame("cards", &two))
        .expect("compares")
    else {
        panic!("a change of 2 differs under a tolerance of 1");
    };
    let diff = mismatch.diff().expect("same size, so a pixel diff");
    assert_eq!((diff.mismatched_pixels(), diff.max_channel_diff()), (1, 2));
}

#[test]
pub(crate) fn an_exact_record_refuses_a_change_of_one() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 0);
    blessed(&store, "blend", &pixels());
    let one = moved(1);
    let outcome = store
        .compare(&canonical(), &frame("blend", &one))
        .expect("compares");
    assert!(matches!(outcome, GoldenOutcome::Differs(_)), "{outcome:?}");
}

#[test]
pub(crate) fn a_mismatch_writes_the_actual_expected_and_diff_images() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 0);
    blessed(&store, "text", &pixels());
    let two = moved(2);
    let GoldenOutcome::Differs(mismatch) = store
        .compare(&canonical(), &frame("text", &two))
        .expect("compares")
    else {
        panic!("a moved pixel differs");
    };
    let out = dir.path().join("failures");
    let written = mismatch.write_images(&out).expect("the images are written");
    let names: Vec<String> = written
        .iter()
        .map(|path| {
            path.file_name()
                .expect("a file")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        ["text.actual.png", "text.expected.png", "text.diff.png"]
    );
    let read = |name: &str| {
        image::open(out.join(name))
            .expect("a written image decodes")
            .into_rgba8()
    };
    assert_eq!(read("text.actual.png").as_raw(), &two);
    assert_eq!(read("text.expected.png").as_raw(), &pixels());
    let diff = read("text.diff.png");
    assert_eq!(
        diff.get_pixel(1, 1).0,
        [255, 0, 128, 255],
        "pixel 5 is marked"
    );
    assert_ne!(diff.get_pixel(0, 0).0, [255, 0, 128, 255], "pixel 0 is not");
}

#[test]
pub(crate) fn a_missing_reference_differs_and_writes_only_the_actual() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 1);
    let rgba = pixels();
    let GoldenOutcome::Differs(mismatch) = store
        .compare(&canonical(), &frame("scene3d", &rgba))
        .expect("compares")
    else {
        panic!("no reference is a difference, never a pass");
    };
    assert!(mismatch.diff().is_none());
    assert!(
        mismatch.to_string().contains("has no reference"),
        "{mismatch}"
    );
    let written = mismatch
        .write_images(&dir.path().join("failures"))
        .expect("the actual is written");
    assert_eq!(written.len(), 1);
    assert!(
        !store.reference_path("scene3d").exists(),
        "compare blesses nothing"
    );
}

#[test]
pub(crate) fn a_reference_of_another_size_differs() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 1);
    blessed(&store, "backdrop", &pixels());
    let wide = vec![0; (SIDE * 2 * SIDE * 4) as usize];
    let outcome = store
        .compare(
            &canonical(),
            &GoldenFrame::try_new("backdrop", SIDE * 2, SIDE, &wide).expect("a valid frame"),
        )
        .expect("compares");
    let GoldenOutcome::Differs(mismatch) = outcome else {
        panic!("a resized frame differs: {outcome:?}");
    };
    assert!(mismatch.diff().is_none());
    assert!(mismatch.to_string().contains("8x4"), "{mismatch}");
}

#[test]
pub(crate) fn another_adapter_cannot_verify_and_blesses_nothing() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 1);
    let rgba = pixels();
    let others = [
        AdapterIdentity::new(
            "llvmpipe (LLVM 21.1.0, 256 bits)",
            "Mesa 25.2.8 (LLVM 20.1.2)",
            "vulkan",
        )
        .rasterizer_threads(Some(1)),
        AdapterIdentity::new(
            "llvmpipe (LLVM 20.1.2, 256 bits)",
            "Mesa 26.2.4 (LLVM 20.1.2)",
            "vulkan",
        )
        .rasterizer_threads(Some(1)),
        AdapterIdentity::new(
            "llvmpipe (LLVM 20.1.2, 256 bits)",
            "Mesa 25.2.8 (LLVM 20.1.2)",
            "gl",
        )
        .rasterizer_threads(Some(1)),
        AdapterIdentity::new(
            "llvmpipe (LLVM 20.1.2, 256 bits)",
            "Mesa 25.2.8 (LLVM 20.1.2)",
            "vulkan",
        ),
    ];
    for other in &others {
        let blessing = store
            .bless(other, &frame("cards", &rgba))
            .expect("a refused bless is an outcome");
        assert!(
            matches!(blessing, GoldenOutcome::CannotVerify { .. }),
            "{other}: {blessing:?}"
        );
        assert!(
            !store.reference_path("cards").exists(),
            "{other} wrote a reference"
        );
    }
    blessed(&store, "cards", &rgba);
    for other in &others {
        let outcome = store
            .compare(other, &frame("cards", &rgba))
            .expect("compares");
        let GoldenOutcome::CannotVerify { named, run } = outcome else {
            panic!("{other}: an equal frame on another adapter proves nothing: {outcome:?}");
        };
        assert_eq!((&named, &run), (&canonical(), other));
    }
}

/// Red-check: skip the frame of every other adapter.
/// ```diff
/// src/pixels/golden.rs
/// -            self.likeness
/// +            return Ok(self.cannot_verify(run));
/// ```
#[test]
pub(crate) fn another_adapter_is_held_to_look_alike_where_the_record_says_how() {
    let dir = tempfile::tempdir().expect("scratch directory");
    blessed(&store_in(dir.path(), 0), "cards", &pixels());
    let record = dir.path().join("goldens.toml");
    let text = std::fs::read_to_string(&record).expect("the scratch record is read");
    std::fs::write(
        &record,
        format!("{text}\n[likeness]\nbeyond = 4\ndrift = 4.0\n"),
    )
    .expect("the scratch record is written");
    let store = GoldenStore::open(dir.path()).expect("the scratch record opens");
    let card = AdapterIdentity::new("a card", "its driver", "dx12");
    let held = |name, rgba: &[u8]| store.compare(&card, &frame(name, rgba)).expect("compares");

    let near = held("cards", &moved(3));
    assert!(
        matches!(&near, GoldenOutcome::Alike { likeness } if likeness.beyond() <= 4),
        "{near:?}"
    );
    let faded: Vec<u8> = pixels().iter().map(|value| value / 2).collect();
    let GoldenOutcome::Differs(mismatch) = held("cards", &faded) else {
        panic!("a frame of half the light is not like its reference");
    };
    assert!(mismatch.to_string().contains("is not like"), "{mismatch}");
    let written = mismatch
        .write_images(&dir.path().join("failures"))
        .expect("the images are written");
    assert_eq!(written.len(), 3, "{written:?}");
    let small = GoldenFrame::try_new("cards", 1, 1, &[0; 4]).expect("a valid frame");
    let small = store.compare(&card, &small).expect("compares");
    assert!(matches!(small, GoldenOutcome::Differs(_)), "{small:?}");
    let unknown = held("no_such_card", &pixels());
    assert!(
        matches!(unknown, GoldenOutcome::CannotVerify { .. }),
        "{unknown:?}"
    );
    // On the named adapter the room of the others changes nothing.
    let named = store
        .compare(&canonical(), &frame("cards", &moved(1)))
        .expect("compares");
    assert!(matches!(named, GoldenOutcome::Differs(_)), "{named:?}");
    // Nor does another adapter bless.
    let blessing = store
        .bless(&card, &frame("cards", &moved(3)))
        .expect("answers");
    assert!(
        matches!(blessing, GoldenOutcome::CannotVerify { .. }),
        "{blessing:?}"
    );
    for drift in ["nan", "inf", "-1.0"] {
        std::fs::write(
            &record,
            format!("{text}\n[likeness]\nbeyond = 4\ndrift = {drift}\n"),
        )
        .expect("the scratch record is written");
        let refused = GoldenStore::open(dir.path()).expect_err("no limit at all");
        assert!(refused.to_string().contains("drift"), "{refused}");
    }
}

#[test]
pub(crate) fn a_bless_rewrites_only_a_changed_reference() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 1);
    blessed(&store, "cards", &pixels());
    let again = store
        .bless(&canonical(), &frame("cards", &pixels()))
        .expect("the bless reads");
    assert!(matches!(again, GoldenOutcome::Unchanged), "{again:?}");
    // Within the tolerance, yet not equal: the bless takes the new frame.
    let one = moved(1);
    blessed(&store, "cards", &one);
    let decoded = image::open(store.reference_path("cards"))
        .expect("the reference decodes")
        .into_rgba8();
    assert_eq!(decoded.as_raw(), &one);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .expect("lists")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".blessing"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "the staged image was renamed into place"
    );
}

#[test]
pub(crate) fn a_name_or_size_outside_the_rules_is_refused() {
    let rgba = pixels();
    for name in [
        "",
        "Cards",
        "../cards",
        "cards.png",
        "card s",
        &"a".repeat(97),
    ] {
        assert!(
            matches!(
                GoldenFrame::try_new(name, SIDE, SIDE, &rgba),
                Err(GoldenError::Name(_))
            ),
            "{name:?} is accepted"
        );
    }
    assert!(GoldenFrame::try_new(&"a".repeat(96), SIDE, SIDE, &rgba).is_ok());
    for (width, height, len) in [(SIDE, SIDE, rgba.len() - 1), (0, 0, 0), (4097, 1, 4097 * 4)] {
        let bytes = vec![0; len];
        assert!(
            matches!(
                GoldenFrame::try_new("cards", width, height, &bytes),
                Err(GoldenError::FrameSize { .. })
            ),
            "{width}x{height} with {len} bytes is accepted"
        );
    }
    assert!(try_compare_rgba8(&rgba, &rgba[4..], SIDE, SIDE, 0).is_err());
    assert!(try_compare_rgba8(&[], &[], u32::MAX, u32::MAX, 0).is_err());
}

#[test]
pub(crate) fn a_record_that_is_missing_or_misspelled_is_refused() {
    let dir = tempfile::tempdir().expect("scratch directory");
    assert!(matches!(
        GoldenStore::open(dir.path()),
        Err(GoldenError::Record { .. })
    ));
    let store = store_in(dir.path(), 1);
    assert_eq!(store.adapter(), &canonical());
    assert_eq!(store.max_channel_diff(), 1);
    std::fs::write(
        dir.path().join("goldens.toml"),
        "[adapter]\nname = \"x\"\ndriver_info = \"y\"\nbackend = \"vulkan\"\nthreads = 1\n\n\
         [tolerance]\nmax_channel_diff = 1\n",
    )
    .expect("written");
    assert!(matches!(
        GoldenStore::open(dir.path()),
        Err(GoldenError::Record { .. })
    ));
}

#[test]
pub(crate) fn a_store_begins_with_the_adapter_of_its_first_run() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let dir = dir.path().join("tests/goldens");
    // A driver's words are its own: a quote and a backslash survive the record.
    let first = AdapterIdentity::new("a \"soft\" adapter", "driver\\1", "vulkan")
        .rasterizer_threads(Some(1));

    // The tests of one run begin the store at once, and each reads a whole record.
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let store = GoldenStore::open_or_begin(&dir, &first).expect("the store begins");
                assert_eq!(store.adapter(), &first);
                assert_eq!(store.max_channel_diff(), 0);
            });
        }
    });
    let names: Vec<_> = std::fs::read_dir(&dir)
        .expect("the directory is there")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, ["goldens.toml"], "no staged record is left");

    let record = std::fs::read(dir.join("goldens.toml")).expect("read");
    let store = GoldenStore::open_or_begin(&dir, &canonical()).expect("the store opens");
    assert_eq!(
        store.adapter(),
        &first,
        "a later run does not rename the adapter"
    );
    assert_eq!(
        std::fs::read(dir.join("goldens.toml")).expect("read"),
        record
    );
}

#[test]
pub(crate) fn a_reference_that_does_not_decode_is_an_error() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 1);
    std::fs::write(store.reference_path("cards"), b"not a png").expect("written");
    let rgba = pixels();
    assert!(matches!(
        store.compare(&canonical(), &frame("cards", &rgba)),
        Err(GoldenError::Reference { .. })
    ));
}

#[test]
pub(crate) fn a_png_is_written_at_its_size_or_refused() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let store = store_in(dir.path(), 0);
    // A 4 x 2 frame: a swapped width and height reads back as a frame of another size.
    let rgba: Vec<u8> = pixels().into_iter().take(4 * 2 * 4).collect();
    write_png(&store.reference_path("wide"), &rgba, 4, 2).expect("the PNG is written");
    let held = GoldenFrame::try_new("wide", 4, 2, &rgba).expect("a valid frame");
    assert!(matches!(
        store.compare(&canonical(), &held),
        Ok(GoldenOutcome::Matches {
            max_channel_diff: 0
        })
    ));

    for (width, height, len) in [(4, 2, 31), (0, 2, 0), (4097, 1, 4097 * 4)] {
        let bytes = vec![0; len];
        assert!(
            matches!(
                write_png(&dir.path().join("refused.png"), &bytes, width, height),
                Err(GoldenError::FrameSize { .. })
            ),
            "{width} x {height} with {len} bytes"
        );
    }
    assert!(!dir.path().join("refused.png").exists());
}

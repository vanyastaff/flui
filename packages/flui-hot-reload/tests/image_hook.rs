//! `ImageReloadHook` over real images: each manifest `flui run` writes maps one image, which
//! stays mapped, and the image a build owner is lent tells its own code from an earlier image's
//! and from the development dylib's (ADR-0394 §1, §2).
#![expect(
    unsafe_code,
    reason = "the test resolves an image's exported entry to compare its address"
)]

use std::path::{Path, PathBuf};

use flui_hot_reload::{BuildManifest, DynLib, ImageReloadHook, image};
use flui_sdk::view::dev_reload::{
    CodeAddress, CodeVersion, DevReloadHook, LayoutEpoch, ReloadEvent, ReloadWake, Revision,
};

use crate::worker_lifetime::compile_fixture;

/// An image as `#[flui::main]` exports one, with an entry that records that it ran in the file
/// `MARK` names and an adopter table of one entry, for the view named `VIEW`. The entry has the
/// layout of `AdopterEntry`, two pointers whose all-zero form is empty; its adopter is never
/// called, so a plain `fn()` stands in for it.
const IMAGE: &str = r#"
#[unsafe(no_mangle)]
pub extern "Rust" fn flui_image_entry() {
    std::fs::write("MARK", b"ran").expect("the entry marks that it ran");
}

#[repr(C)]
pub struct Entry(Option<fn() -> &'static str>, Option<fn()>);

fn view() -> &'static str {
    "VIEW"
}

fn adopt() {}

static TABLE: [Entry; 1] = [Entry(Some(view), Some(adopt))];

#[unsafe(no_mangle)]
pub extern "Rust" fn flui_image_adopters() -> &'static [Entry] {
    &TABLE
}
"#;

fn version(revision: u64) -> CodeVersion {
    CodeVersion::new(
        LayoutEpoch::try_new(1).expect("not zero"),
        Revision::try_new(revision).expect("not zero"),
    )
}

/// Write the manifest naming `image` as `revision`, as `flui run` does once it staged it.
fn stage(manifest: &Path, image: &Path, revision: u64) {
    let json = serde_json::to_vec(&BuildManifest::new(image.to_path_buf(), version(revision)))
        .expect("a manifest serializes");
    let staged = manifest.with_extension("new");
    std::fs::write(&staged, json).expect("write the manifest");
    std::fs::rename(staged, manifest).expect("replace the manifest");
}

/// The address of `image`'s entry, which is inside its code.
fn entry_of(image: &Path) -> CodeAddress {
    let lib = DynLib::open(image).expect("the image is mapped already");
    // SAFETY: only the symbol's address is read. This handle is a second reference to an image
    // the hook keeps mapped, so closing it unmaps nothing.
    let entry = unsafe { lib.symbol(image::ENTRY_SYMBOL) }.expect("the image exports its entry");
    CodeAddress::new(entry as usize)
}

fn image(directory: &Path, name: &str) -> PathBuf {
    let mark = directory.join(format!("{name}.ran"));
    compile_fixture(
        directory,
        name,
        &IMAGE
            .replace("MARK", &mark.to_string_lossy())
            .replace("VIEW", &format!("fixture::{name}")),
    )
}

#[test]
fn each_manifest_maps_an_image_whose_code_its_build_owner_tells_apart() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let first = image(directory.path(), "image_first");
    let second = image(directory.path(), "image_second");
    let manifest = directory.path().join("image.json");
    let mut hook = ImageReloadHook::new(&manifest);

    stage(&manifest, &first, 1);
    hook.attach(ReloadWake::new(|| {}));
    assert_eq!(
        hook.poll(),
        ReloadEvent::Loaded(version(1)),
        "the first poll reports the image the attach mapped"
    );
    assert_eq!(hook.poll(), ReloadEvent::Unchanged);

    hook.run_entry();
    assert!(
        directory.path().join("image_first.ran").exists(),
        "a restart runs the entry of the image mapped last"
    );
    // Lent as a reassemble to the first version is, before a later image is mapped.
    let first_code = hook
        .image_code(version(1))
        .expect("the first image is mapped");

    stage(&manifest, directory.path().join("missing.so").as_path(), 2);
    assert_eq!(
        hook.poll(),
        ReloadEvent::Unchanged,
        "an image that cannot be mapped is not loaded"
    );
    assert_eq!(
        hook.loaded_version(),
        Some(version(1)),
        "an image that cannot be mapped leaves the last one"
    );

    stage(&manifest, &second, 3);
    assert_eq!(hook.poll(), ReloadEvent::Loaded(version(3)));
    assert_eq!(hook.loaded_version(), Some(version(3)));
    assert!(
        hook.image_code(version(2)).is_none(),
        "no image of a version mapped none"
    );

    let (in_first, in_second) = (entry_of(&first), entry_of(&second));
    let dylib = CodeAddress::new(
        each_manifest_maps_an_image_whose_code_its_build_owner_tells_apart as fn() as usize,
    );
    let second_code = hook
        .image_code(version(3))
        .expect("the second image is mapped");
    let late_first_code = hook
        .image_code(version(1))
        .expect("an image stays mapped once a later one is");
    assert!(first_code.is_current(in_first));
    assert!(
        first_code.is_current(in_second) && late_first_code.is_current(in_second),
        "the code of an image mapped after it reads as current, whenever it was lent: it is newer"
    );
    assert!(second_code.is_current(in_second));
    assert!(
        !second_code.is_current(in_first),
        "an earlier image's code is behind"
    );
    assert!(
        first_code.is_current(dylib) && second_code.is_current(dylib),
        "code in no image is the development dylib's, which no reload replaces"
    );
    assert!(
        second_code.adopter("fixture::image_second").is_some(),
        "an image adopts the views its table names"
    );
    assert!(
        second_code.adopter("fixture::image_first").is_none()
            && late_first_code.adopter("fixture::image_first").is_some(),
        "each image adopts by its own table"
    );

    hook.run_entry();
    assert!(
        directory.path().join("image_second.ran").exists(),
        "a restart runs the entry of the image mapped last"
    );
}

/// A launcher runs the first image's entry before the loop attaches the hook: the entry maps the
/// image the manifest names, and the attach finds it mapped and reports it at the first poll.
#[test]
fn a_launchers_entry_maps_the_first_image_before_the_attach() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let first = image(directory.path(), "image_launched");
    let manifest = directory.path().join("image.json");
    stage(&manifest, &first, 1);
    let mut hook = ImageReloadHook::new(&manifest);

    hook.run_entry();
    assert!(
        directory.path().join("image_launched.ran").exists(),
        "the entry of the image the manifest names runs"
    );
    assert_eq!(hook.loaded_version(), Some(version(1)));
    hook.attach(ReloadWake::new(|| {}));
    assert_eq!(
        hook.poll(),
        ReloadEvent::Loaded(version(1)),
        "the first poll reports the image the application was composed from"
    );
    assert_eq!(hook.poll(), ReloadEvent::Unchanged, "and maps it once");
}

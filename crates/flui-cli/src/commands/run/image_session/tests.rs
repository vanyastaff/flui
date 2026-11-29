use std::path::{Path, PathBuf};

use super::{ImageSession, Project};
use crate::build::util::environment::rust_host_triple;
use crate::commands::run::dev_dylib::Plan;
use crate::commands::run::dev_dylib::tests::{Fixture, id};
use crate::commands::run::{AppChild, DesktopBuild, ReloadStrategy as _};

/// The session of the fixture's application, whose stand-in launcher returns at once.
fn session(fixture: &Fixture) -> ImageSession {
    let app = fixture.app();
    let metadata = fixture.metadata();
    let plan = Plan::of(&metadata, &id(&metadata, "app")).expect("a plan");
    let project = Project {
        workspace_root: app.clone(),
        library_manifest: app.join("Cargo.toml"),
        library_root: super::canonical_or_given(&app.join("src")),
        target_directory: app.join("target"),
        host: rust_host_triple(&app).expect("the host"),
    };
    ImageSession::new(
        project,
        plan,
        DesktopBuild::default(),
        None,
        false,
        None,
        None,
        Vec::new(),
        false,
    )
}

/// The manifest the launcher reads: the staged image it names and the version.
fn manifest(session: &ImageSession) -> (PathBuf, u64, u64) {
    let path = session.manifest().expect("an image was staged");
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read the manifest")).expect("JSON");
    (
        PathBuf::from(json["path"].as_str().expect("the image's path")),
        json["layout"].as_u64().expect("the layout"),
        json["revision"].as_u64().expect("the revision"),
    )
}

/// Whether `image` is a staged copy that exports the image entry.
fn is_staged_image(session: &ImageSession, image: &Path) -> bool {
    let staging = session.staging.as_ref().expect("the staging directory");
    image.starts_with(staging.directory())
        && super::exports_entry(image).expect("the staged image reads")
}

/// The run's start stages the first image as version 1 of layout 1 and starts the launcher on
/// the manifest naming it; a body edit stages a later revision of the same layout, an edit of a
/// function's signature a new layout, each image a new staged copy.
#[test]
fn each_edit_stages_an_image_the_manifest_names_with_its_version() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    let mut child: Option<AppChild> = None;
    session
        .build_and_spawn(&mut child)
        .expect("the first image builds and the launcher starts");
    assert!(child.is_some(), "the launcher was started");
    let (first, layout, revision) = manifest(&session);
    assert_eq!((layout, revision), (1, 1));
    assert!(is_staged_image(&session, &first));

    let lib = fixture.app().join("src/lib.rs");
    let source = std::fs::read_to_string(&lib).expect("read the library");
    let body = source.replace(
        "{ dep::value() + member::value() }",
        "{ dep::value() + member::value() + 1 }",
    );
    assert_ne!(body, source, "the fixture's body is edited");
    std::fs::write(&lib, &body).expect("edit a body");
    session
        .on_change(std::slice::from_ref(&lib), &mut child)
        .expect("the body edit builds");
    let (second, layout, revision) = manifest(&session);
    assert_eq!((layout, revision), (1, 2), "a body edit keeps the layout");
    assert!(is_staged_image(&session, &second));
    assert_ne!(second, first, "the edited image is a copy of its own");

    let shape = body.replace("pub fn run() -> u32", "pub fn run() -> u32 where u32: Copy");
    let shape = format!("{shape}\npub fn added(value: u32) -> u32 {{ value }}\n");
    std::fs::write(&lib, &shape).expect("edit a shape");
    session
        .on_change(&[lib], &mut child)
        .expect("the shape edit builds");
    let (third, layout, revision) = manifest(&session);
    assert_eq!((layout, revision), (2, 3), "a shape edit gets a new layout");
    assert!(is_staged_image(&session, &third));
    assert_ne!(third, second);
}

/// A file outside the library's sources is a dependency change, which replaces the process with
/// the dylib built again; a file of the sources is placed by its shape.
#[test]
fn only_a_file_outside_the_librarys_sources_is_a_dependency_change() {
    let fixture = Fixture::new(None);
    let session = session(&fixture);
    let changes = session.changes(&[
        fixture.app().join("Cargo.lock"),
        fixture.app().join("src/lib.rs"),
    ]);
    assert_eq!(
        changes,
        [super::placement::Changed::Dependency {
            path: super::canonical_or_given(&fixture.app().join("Cargo.lock")),
        }]
    );
}

use std::path::{Path, PathBuf};

use flui_protocol::reload::{ReloadReply, ReloadTier};

use super::{ImageSession, Project};
use crate::build::toolchain::environment::rust_host_triple;
use crate::commands::run::dev_dylib::Plan;
use crate::commands::run::dev_dylib::tests::{Fixture, id};
use crate::commands::run::{AppChild, DesktopBuild, Reload, ReloadStrategy as _, stop_and_report};

/// The session of the fixture's application, whose stand-in launcher runs for a minute.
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
    let mut session = ImageSession::new(
        project,
        plan,
        static_build(fixture),
        None,
        false,
        None,
        None,
        Vec::new(),
        super::AppAsks::default(),
    );
    assert_eq!(
        session.recorder,
        std::env::current_exe().ok(),
        "a session names the running executable, `flui`, its image builds' recorder"
    );
    // This test binary is not `flui`, and cannot be cargo's rustc wrapper: every image builds
    // through cargo. `image_compile`'s tests run a recorded compile, and `cli_run`'s record one
    // through the binary.
    session.recorder = None;
    session
}

/// The static build a session falls back to: a package of its own beside the fixture, whose
/// binary `app` runs for a minute. The fixture's library builds only with the reload `cfg`, so
/// its own package has no static build, and the build is named by its manifest, so it never
/// builds the package of the test's working directory.
fn static_build(fixture: &Fixture) -> DesktopBuild {
    let package = fixture
        .app()
        .parent()
        .expect("the fixture's root")
        .join("static");
    std::fs::create_dir_all(package.join("src")).expect("the static package's directory");
    std::fs::write(
        package.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
    )
    .expect("the static package's manifest");
    std::fs::write(
        package.join("src/main.rs"),
        "fn main() { std::thread::sleep(std::time::Duration::from_secs(60)); }\n",
    )
    .expect("the static package's binary");
    DesktopBuild {
        selection: vec![
            "--manifest-path".to_owned(),
            package.join("Cargo.toml").to_string_lossy().into_owned(),
            "--bin".to_owned(),
            "app".to_owned(),
        ],
        binary: "app".to_owned(),
        ..DesktopBuild::default()
    }
}

/// The app the session started, stopped when the test ends, whichever way it ends.
struct Running(Option<AppChild>);

impl Drop for Running {
    fn drop(&mut self) {
        stop_and_report(&mut self.0);
    }
}

impl Running {
    fn pid(&self) -> u32 {
        self.0.as_ref().expect("the launcher runs").id()
    }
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

/// The tier `reload` applied.
fn tier(reload: &Reload) -> ReloadTier {
    match &reload.outcome {
        ReloadReply::Applied { tier, .. } => *tier,
        other => panic!("the build applied nothing: {other:?}"),
    }
}

/// The fixture's library with its `run` body edited to add `n`.
fn edit_body(fixture: &Fixture, n: u32) -> PathBuf {
    let lib = fixture.app().join("src/lib.rs");
    let source = std::fs::read_to_string(&lib).expect("read the library");
    let edited = source.replacen(
        "dep::value() + member::value()",
        &format!("dep::value() + member::value() + {n}"),
        1,
    );
    assert_ne!(edited, source, "the fixture's body is edited");
    std::fs::write(&lib, edited).expect("edit a body");
    lib
}

/// The run's start stages the first image as version 1 of layout 1 and starts the launcher on
/// the manifest naming it. While it runs, a body edit is published to it as a later revision of
/// the same layout, to reassemble, and a call of an added function as a new layout, to restart in the
/// process: neither replaces the process, and each names a staged copy of its own.
#[test]
fn each_edit_stages_an_image_the_manifest_names_with_its_version() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    let mut app = Running(None);
    let started = session
        .build_and_spawn(&mut app.0)
        .expect("the first image builds and the launcher starts");
    assert_eq!(tier(&started), ReloadTier::ProcessRestart);
    let pid = app.pid();
    let (first, layout, revision) = manifest(&session);
    assert_eq!((layout, revision), (1, 1));
    assert!(is_staged_image(&session, &first));

    let lib = edit_body(&fixture, 1);
    let body = session
        .on_change(std::slice::from_ref(&lib), &mut app.0)
        .expect("the body edit builds");
    assert_eq!(tier(&body), ReloadTier::Reassemble);
    let (second, layout, revision) = manifest(&session);
    assert_eq!((layout, revision), (1, 2), "a body edit keeps the layout");
    assert!(is_staged_image(&session, &second));
    assert_ne!(second, first, "the edited image is a copy of its own");

    let source = std::fs::read_to_string(&lib)
        .expect("read the library")
        .replacen(
            "dep::value() + member::value()",
            "added(dep::value()) + member::value()",
            1,
        );
    std::fs::write(
        &lib,
        format!("{source}\npub fn added(value: u32) -> u32 {{ value * 2 }}\n"),
    )
    .expect("edit a shape");
    let shape = session
        .on_change(&[lib], &mut app.0)
        .expect("the shape edit builds");
    assert_eq!(tier(&shape), ReloadTier::Restart);
    let (third, layout, revision) = manifest(&session);
    assert_eq!((layout, revision), (2, 3), "a shape edit gets a new layout");
    assert!(is_staged_image(&session, &third));
    assert_ne!(third, second);
    assert_eq!(app.pid(), pid, "the process was not replaced");
    assert!(
        first.is_file() && second.is_file(),
        "the images the process mapped are kept while it runs"
    );
}

/// The edit past the images one process may map replaces the process, and the images the
/// stopped process mapped go.
#[test]
fn an_image_past_the_limit_restarts_the_process() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    session.image_limit = 2;
    let mut app = Running(None);
    session.build_and_spawn(&mut app.0).expect("the start");
    let pid = app.pid();
    let (first, ..) = manifest(&session);
    let within = session
        .on_change(&[edit_body(&fixture, 1)], &mut app.0)
        .expect("the second image");
    assert_eq!(tier(&within), ReloadTier::Reassemble);
    assert_eq!(app.pid(), pid);
    let past = session
        .on_change(&[edit_body(&fixture, 2)], &mut app.0)
        .expect("the third image");
    assert_eq!(tier(&past), ReloadTier::ProcessRestart);
    assert_ne!(app.pid(), pid, "a new process maps the third image");
    let (third, ..) = manifest(&session);
    assert!(third.is_file());
    assert!(!first.exists(), "the stopped process's images go");
}

/// A dependency edit whose dylib build failed leaves the run without a dylib: the next save,
/// of the library alone, builds the dylib again and replaces the process with the held change.
#[test]
fn a_failed_dylib_build_is_built_again_by_the_next_edit() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    let mut app = Running(None);
    session.build_and_spawn(&mut app.0).expect("the start");
    let pid = app.pid();
    let dylib = session.dev.as_ref().expect("the dylib").dylib.clone();
    let built_at = || {
        std::fs::metadata(&dylib)
            .and_then(|meta| meta.modified())
            .expect("the dylib's time")
    };
    let first_built = built_at();
    let dep = fixture.root.join("dep/src/lib.rs");
    let source = std::fs::read_to_string(&dep).expect("read the dependency");
    std::fs::write(&dep, format!("{source}\nnot rust\n")).expect("break the dependency");
    let failed = session
        .on_change(std::slice::from_ref(&dep), &mut app.0)
        .expect("the run goes on");
    assert!(matches!(failed.outcome, ReloadReply::Failed(_)));
    assert_eq!(app.pid(), pid, "a failed build leaves the app running");
    std::fs::write(&dep, source.replace("{ 1 }", "{ 3 }")).expect("fix the dependency");
    let rebuilt = session
        .on_change(&[edit_body(&fixture, 1)], &mut app.0)
        .expect("the library edit builds");
    assert_eq!(
        tier(&rebuilt),
        ReloadTier::ProcessRestart,
        "the held dependency change replaces the process"
    );
    assert_ne!(app.pid(), pid);
    assert!(built_at() > first_built, "the dylib was built again");
}

/// A file cargo reads for the package (the manifest, the lock file and the build script beside
/// it, a configuration under `.cargo`) is a dependency change wherever the library's root is,
/// `src` or the package's own (`path = "lib.rs"`), since the image's recorded compile holds what
/// it said; so is a file outside the package's directory and the library's sources. Each replaces
/// the process with the dylib built again. A Rust source of the library is placed by its shape,
/// and another file only when the last image's build read it.
#[test]
fn a_file_outside_the_library_sources_or_one_cargo_reads_is_a_dependency_change() {
    let fixture = Fixture::new(None);
    let session = session(&fixture);
    let at = |file: &str| super::canonical_or_given(&fixture.app().join(file));
    let read_by_cargo = ["Cargo.toml", "Cargo.lock", "build.rs", ".cargo/config.toml"].map(at);
    let dependencies = || {
        read_by_cargo
            .clone()
            .into_iter()
            .chain(
                [fixture.root.join("dep/src/lib.rs")].map(|path| super::canonical_or_given(&path)),
            )
            .map(|path| super::placement::NonSourceChange::Dependency { path })
            .collect::<Vec<super::placement::NonSourceChange>>()
    };
    let mut paths = read_by_cargo.to_vec();
    paths.extend([
        fixture.root.join("dep/src/lib.rs"),
        fixture.app().join("src/lib.rs"),
        fixture.app().join("src/notes.txt"),
        fixture.app().join("src/Cargo.toml"),
        fixture.app().join("README.md"),
    ]);
    assert_eq!(
        session.changes(&paths),
        dependencies(),
        "the library in `src`"
    );

    let mut package_root = session;
    package_root.project.library_root = at("");
    let mut paths = read_by_cargo.to_vec();
    paths.extend([
        fixture.root.join("dep/src/lib.rs"),
        fixture.app().join("lib.rs"),
        fixture.app().join("notes.txt"),
    ]);
    assert_eq!(
        package_root.changes(&paths),
        dependencies(),
        "the library at the package's root"
    );
}

/// A file of the library's sources that the last image's build read is a `Read` change, which
/// takes a restart; one it did not read changes nothing.
#[test]
fn a_file_the_image_read_is_a_read_change() {
    let fixture = Fixture::new(None);
    let lib = fixture.app().join("src/lib.rs");
    let source = std::fs::read_to_string(&lib).expect("read the library");
    std::fs::write(
        &lib,
        format!("{source}\npub const NOTES: &str = include_str!(\"notes.txt\");\n"),
    )
    .expect("include a file");
    std::fs::write(fixture.app().join("src/notes.txt"), "notes").expect("write the file");
    let mut session = session(&fixture);
    let mut app = Running(None);
    session.build_and_spawn(&mut app.0).expect("the start");
    let notes = super::canonical_or_given(&fixture.app().join("src/notes.txt"));
    assert_eq!(
        session.changes(&[notes.clone(), fixture.app().join("src/scratch.txt")]),
        [super::placement::NonSourceChange::Read { path: notes }]
    );
}

/// A client's restart restarts the running app in its process, with a new layout.
#[test]
fn a_clients_restart_restarts_in_the_process() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    let mut app = Running(None);
    session.build_and_spawn(&mut app.0).expect("the start");
    let pid = app.pid();
    let restarted = session
        .restart_in_process(&mut app.0)
        .expect("the image builds");
    assert_eq!(tier(&restarted), ReloadTier::Restart);
    assert_eq!(app.pid(), pid);
    let (_, layout, revision) = manifest(&session);
    assert_eq!((layout, revision), (2, 2));
}

/// `R` rebuilds the dylib beside the running app; when only the image then fails, the running process
/// still has the dylib it started with, so the image the next save builds against the new one
/// replaces the process.
#[test]
fn an_image_against_a_dylib_the_process_did_not_start_with_replaces_it() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    let mut app = Running(None);
    session.build_and_spawn(&mut app.0).expect("the start");
    let pid = app.pid();
    let lib = fixture.app().join("src/lib.rs");
    let source = std::fs::read_to_string(&lib).expect("read the library");
    // Only the image fails: the dylib build compiles the library without the image cfg.
    std::fs::write(
        &lib,
        format!("{source}\n#[cfg(flui_dev_image)]\ncompile_error!(\"the image fails\");\n"),
    )
    .expect("break the image");
    let failed = session.restart(&mut app.0).expect("the run goes on");
    assert!(matches!(failed.outcome, ReloadReply::Failed(_)));
    assert_eq!(app.pid(), pid, "a failed build leaves the app running");
    std::fs::write(&lib, &source).expect("fix the library");
    let rebuilt = session
        .on_change(&[edit_body(&fixture, 1)], &mut app.0)
        .expect("the body edit builds");
    assert_eq!(tier(&rebuilt), ReloadTier::ProcessRestart);
    assert_ne!(app.pid(), pid);
}

/// An application whose library names its crate types (`rlib`, `dylib`, or `lib` beside a
/// `cdylib` for a mobile build) reloads as an image like one that names none; one that builds
/// only a `cdylib` has no library the images can stand for, and is restarted.
#[test]
fn a_library_that_names_its_crate_types_reloads_as_an_image() {
    let fixture = Fixture::new(None);
    let manifest = fixture.app().join("Cargo.toml");
    let original = std::fs::read_to_string(&manifest).expect("the app's manifest");
    for (crate_types, images) in [
        (None, true),
        (Some(r#"["rlib"]"#), true),
        (Some(r#"["dylib"]"#), true),
        (Some(r#"["lib", "cdylib"]"#), true),
        (Some(r#"["cdylib"]"#), false),
    ] {
        let declared = crate_types.map_or_else(
            || original.clone(),
            |types| {
                original.replacen(
                    "[dependencies]",
                    &format!("[lib]\ncrate-type = {types}\n\n[dependencies]"),
                    1,
                )
            },
        );
        std::fs::write(&manifest, declared).expect("declare the crate types");
        let metadata = fixture.metadata();
        let host = rust_host_triple(&fixture.app()).expect("the host");
        let project = super::image_project_of(&metadata, &id(&metadata, "app"), &host)
            .expect("the project is read");
        assert_eq!(project.is_some(), images, "crate-type = {crate_types:?}");
    }
}

/// Mach-O writes a C symbol behind a `_`: an image built for macOS exports `_flui_image_entry`,
/// which is its entry, while a symbol written without the prefix, or one that only begins like
/// the entry, is not.
#[test]
fn a_mach_o_image_exports_its_entry_behind_the_c_prefix() {
    use object::write::{Mangling, Object, StandardSection, Symbol, SymbolSection};
    use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind, SymbolScope};

    let exports_entry = |name: &[u8], mangling: Mangling| {
        let mut image = Object::new(
            BinaryFormat::MachO,
            Architecture::Aarch64,
            Endianness::Little,
        );
        image.set_mangling(mangling);
        let text = image.section_id(StandardSection::Text);
        image.append_section_data(text, &[0; 4], 4);
        image.add_symbol(Symbol {
            name: name.to_vec(),
            value: 0,
            size: 4,
            kind: SymbolKind::Text,
            scope: SymbolScope::Dynamic,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        let bytes = image.write().expect("the image writes");
        let file = object::File::parse(&*bytes).expect("the image parses");
        super::exports_symbol(&file, b"flui_image_entry").expect("the image's exports")
    };
    assert!(
        exports_entry(b"flui_image_entry", Mangling::MachO),
        "the entry, written as `_flui_image_entry`"
    );
    assert!(
        !exports_entry(b"flui_image_entry", Mangling::None),
        "a Mach-O symbol written without the C prefix"
    );
    assert!(
        !exports_entry(b"flui_image_entry_of_another", Mangling::MachO),
        "a name that only begins like the entry"
    );
}

/// ADR-0096 §4: a dylib past the export budget leaves the run on the static build with a process
/// restart, for body edits too, and a change of the dependencies builds the dylib again and, once
/// it fits, brings the images back with the launcher started on one; a later fallback that
/// replaces the launcher removes the copies it ran. Fails if the fallback stays after the
/// dependencies changed, if a body edit lifts it, if the static build does not watch the lock
/// file, or if the replaced launcher's copies stay.
#[test]
fn a_dylib_past_the_export_table_runs_the_static_build_until_the_dependencies_change() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    session.export_budget = Some(1);
    let mut app = Running(None);
    let _ = session.build_and_spawn(&mut app.0);
    assert!(
        matches!(
            session.fallback,
            Some(super::Fallback {
                why: super::ImageUnavailable::Dylib(_),
                ..
            })
        ),
        "a dylib past the budget falls back"
    );
    assert!(session.dev.is_none() && session.launcher.is_none());

    session.export_budget = None;
    let _ = session.on_change(&[edit_body(&fixture, 1)], &mut app.0);
    assert!(
        session.fallback.is_some(),
        "a body edit keeps the static build"
    );

    let lock = fixture.app().join("Cargo.lock");
    assert!(
        session.watch_paths().iter().any(|(path, _)| *path == lock),
        "the static build watches the lock file whose change lifts it"
    );
    let retried = session
        .on_change(std::slice::from_ref(&lock), &mut app.0)
        .expect("the dylib builds again");
    assert!(
        session.fallback.is_none(),
        "a change of the dependencies retries"
    );
    assert_eq!(tier(&retried), ReloadTier::ProcessRestart);
    let launcher = session.launcher.as_ref().expect("a staged launcher");
    assert!(launcher.path.is_file(), "the launcher runs from its copy");
    assert!(
        launcher
            .path
            .parent()
            .expect("the copies' directory")
            .join(
                session
                    .dev
                    .as_ref()
                    .expect("the dylib")
                    .dylib
                    .file_name()
                    .expect("a name")
            )
            .is_file(),
        "the dylib is staged beside the launcher"
    );
    let running = launcher.path.clone();
    app.pid();

    // The dependencies change again past the budget: the static build the run falls back to
    // replaces the launcher, whose copies go with it.
    session.export_budget = Some(1);
    let fell_back = session
        .on_change(std::slice::from_ref(&lock), &mut app.0)
        .expect("the static build runs");
    assert_eq!(tier(&fell_back), ReloadTier::ProcessRestart);
    assert!(
        session.fallback.is_some(),
        "the dylib past the budget falls back"
    );
    assert!(
        !running.exists(),
        "a fallback that replaced the launcher removes the copies it ran"
    );
}

/// The image file the session staged last, read whole.
fn staged_bytes(session: &ImageSession) -> Vec<u8> {
    std::fs::read(manifest(session).0).expect("read the staged image")
}

/// ADR-0394 §1: an edit of the library's sources runs the image's recorded compile, without
/// cargo, and stages what it wrote, once a build through cargo has taken the record the wrapper
/// wrote; the files the next edit is read against are the ones that compile read. Its error is
/// the edit's, and a compile that cannot run builds through cargo. A client's restart in the
/// process, which names no edit, builds through cargo and keeps the record; an edit outside the
/// sources builds the dylib again, and the record goes with the dylib it was made against.
#[test]
fn an_edit_of_the_sources_runs_the_recorded_compile() {
    let fixture = Fixture::new(None);
    let mut session = session(&fixture);
    let mut app = Running(None);
    session.build_and_spawn(&mut app.0).expect("the start");
    let elsewhere = tempfile::tempdir().expect("a directory");
    let (compile, out) =
        crate::commands::run::dev_dylib::image_compile::tests::recorded_compile(elsewhere.path());
    // What the wrapper writes during a build through cargo, which the session takes after it.
    let record = session
        .staging
        .as_ref()
        .expect("the staging directory")
        .directory()
        .join(super::COMPILE_RECORD);
    compile.write(&record).expect("write the record");
    session
        .restart_in_process(&mut app.0)
        .expect("the build through cargo");
    assert_eq!(
        session.compile,
        Some(compile),
        "the build through cargo takes the record"
    );

    session
        .on_change(&[edit_body(&fixture, 1)], &mut app.0)
        .expect("the edit builds");
    let replayed = std::fs::read_dir(&out)
        .expect("the recorded compile's output")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|file| {
            file.to_string_lossy()
                .ends_with(std::env::consts::DLL_SUFFIX)
        })
        .expect("the recorded compile wrote its image");
    assert_eq!(
        staged_bytes(&session),
        std::fs::read(&replayed).expect("read the recorded compile's image"),
        "the edit staged the recorded compile's image"
    );
    // What the recorded compile read, its relative names taken from its own directory.
    let recorded_source = super::canonical_or_given(&elsewhere.path().join("app/src/lib.rs"));
    assert!(
        session.read.contains(&recorded_source),
        "the read files are the recorded compile's: {:?}",
        session.read
    );

    // An error of the recorded compile is the edit's, and leaves what the last image read.
    let source = std::fs::read_to_string(&recorded_source).expect("the recorded library");
    std::fs::write(
        &recorded_source,
        format!("{source}pub fn broken() -> u32 {{\n    \"\"\n}}\n"),
    )
    .expect("an edit with an error");
    let failed = session
        .on_change(&[edit_body(&fixture, 2)], &mut app.0)
        .expect("the run goes on");
    assert!(
        matches!(failed.outcome, ReloadReply::Failed(_)),
        "{:?}",
        failed.outcome
    );
    assert!(session.read.contains(&recorded_source));
    std::fs::write(&recorded_source, source).expect("the error fixed");

    // A compile that cannot run, here for cargo's lock on its build directory, builds through
    // cargo.
    let lock = std::fs::File::create(
        out.parent()
            .expect("the build directory")
            .join(".cargo-lock"),
    )
    .expect("cargo's lock file");
    lock.lock().expect("hold cargo's lock");
    session
        .on_change(&[edit_body(&fixture, 3)], &mut app.0)
        .expect("the edit builds through cargo");
    drop(lock);
    assert_ne!(
        staged_bytes(&session),
        std::fs::read(&replayed).expect("read the recorded compile's image"),
        "the edit built through cargo"
    );
    assert!(
        session.read.contains(&super::canonical_or_given(
            &fixture.app().join("src/lib.rs")
        )),
        "the read files are cargo's build's: {:?}",
        session.read
    );

    session
        .restart_in_process(&mut app.0)
        .expect("the restart builds");
    assert_ne!(
        staged_bytes(&session),
        std::fs::read(&replayed).expect("read the recorded compile's image"),
        "a restart builds through cargo"
    );
    assert!(session.compile.is_some(), "a restart keeps the record");

    let dep = fixture.root.join("dep/src/lib.rs");
    let source = std::fs::read_to_string(&dep).expect("read the dependency");
    std::fs::write(&dep, source.replace("{ 1 }", "{ 2 }")).expect("edit the dependency");
    session
        .on_change(std::slice::from_ref(&dep), &mut app.0)
        .expect("the dependency edit builds");
    assert!(
        session.compile.is_none(),
        "a dylib built again drops the record of the one before"
    );
}

/// ADR-0394 §1: the recorded compile answers for an edit of the library's package alone. A
/// crate whose manifest sits below the package's, such as a workspace member under a library
/// rooted at the package (`path = "lib.rs"`), is compiled apart, so its edit builds through
/// cargo; so does a restart, which names no file.
#[test]
fn an_edit_of_another_crate_builds_through_cargo() {
    let fixture = Fixture::new(None);
    let session = session(&fixture);
    let app = fixture.app();
    assert!(session.replays(&[app.join("src/lib.rs")]));
    assert!(!session.replays(&[]), "a restart");
    assert!(
        !session.replays(&[app.join("src/lib.rs"), fixture.root.join("dep/src/lib.rs")]),
        "a crate beside the package"
    );

    let member = app.join("member");
    std::fs::create_dir_all(member.join("src")).expect("a member's sources");
    std::fs::write(member.join("Cargo.toml"), "[package]\nname = \"inner\"\n")
        .expect("its manifest");
    std::fs::write(member.join("src/lib.rs"), "").expect("its library");
    let mut package_root = session;
    package_root.project.library_root = super::canonical_or_given(&app);
    assert!(package_root.replays(&[app.join("lib.rs"), app.join("notes.txt")]));
    assert!(
        !package_root.replays(&[member.join("src/lib.rs")]),
        "a crate below the package"
    );
}

#[test]
fn a_desktop_builds_images_unless_the_run_turns_them_off() {
    use std::ffi::OsStr;
    let desktop = cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    ));
    for value in [None, Some(""), Some("1"), Some("true")] {
        assert_eq!(
            super::builds_images(value.map(OsStr::new)),
            desktop,
            "`{}` {value:?}",
            super::IMAGES_VARIABLE
        );
    }
    assert!(
        !super::builds_images(Some(OsStr::new("0"))),
        "`{}=0` runs the static build",
        super::IMAGES_VARIABLE
    );
}

/// Each cause the run restarts the process for, after it handed the running application an image
/// it did not apply, reaches the report with the edit's reason, and the restart runs once; an
/// image the application applied runs no restart and names no cause.
#[test]
fn the_cause_of_a_fallback_restart_reaches_the_report() {
    use flui_protocol::reload::{
        ProcessFallback, ReloadReason, RestartFailureKind, UnappliedSetting, ViewsBehind,
    };

    use crate::agent::reload_outcome::ReloadDisposition;
    use crate::commands::run::{Cause, report_reload};

    let edit = ReloadReason::Bodies {
        file: "src/lib.rs".to_owned(),
    };
    for fallback in [
        ProcessFallback::NoOutcome { waited_ms: 10_000 },
        ProcessFallback::Unapplied {
            settings: vec![UnappliedSetting::Executors],
        },
        ProcessFallback::RestartFailed {
            reason: RestartFailureKind::EntryPanicked,
        },
        ProcessFallback::AgentGone {
            message: "the app exited".to_owned(),
        },
        ProcessFallback::UnrecognizedOutcome,
    ] {
        let mut restarts = Vec::new();
        let reload = super::settled_reload(
            ReloadDisposition::RestartProcess(fallback.clone()),
            Vec::new(),
            Some(edit.clone()),
            |why| {
                restarts.push(why.clone());
                Ok(())
            },
        )
        .expect("the restart succeeds");
        assert_eq!(
            restarts,
            std::slice::from_ref(&fallback),
            "the restart runs once"
        );
        let report = report_reload(reload, &Cause::Requested, std::time::Instant::now());
        assert_eq!(
            report.outcome,
            ReloadReply::applied(ReloadTier::ProcessRestart)
        );
        assert_eq!(report.reason, Some(edit.clone()), "the edit's reason stays");
        assert_eq!(report.fallback, Some(fallback));
    }

    let applied = super::settled_reload(
        ReloadDisposition::Applied(ReloadReply::reassembled(ViewsBehind::new())),
        Vec::new(),
        Some(edit),
        |_| panic!("an applied image restarts nothing"),
    )
    .expect("an applied image reports");
    let report = report_reload(applied, &Cause::Requested, std::time::Instant::now());
    assert_eq!(report.outcome, ReloadReply::reassembled(ViewsBehind::new()));
    assert_eq!(report.fallback, None);
}

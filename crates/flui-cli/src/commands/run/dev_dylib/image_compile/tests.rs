use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use super::{CompileCommand, CompileReplayOutcome, RECORD_VARIABLE, authored_wrapper};

/// `pairs` as a compile's environment.
fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect()
}

/// `args` as a compile's arguments.
fn args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// Of the compiles cargo hands the wrapper, the image's alone is recorded, without the variables
/// of the build that ran it: the wrapper's own and cargo's jobserver, which ends with that build.
/// A package with a build script, whose compile cargo gives `OUT_DIR`, is left to cargo, which runs
/// the script again on an edit.
#[test]
fn the_image_compile_is_recorded_without_the_builds_own_variables() {
    let image = args(&["--crate-name", "app", "--cfg", "flui_dev_image"]);
    let variables = env(&[
        ("CARGO_PKG_NAME", "app"),
        ("CARGO_MAKEFLAGS", "-j --jobserver-auth=3,4"),
        ("MAKEFLAGS", "-j"),
        ("MFLAGS", "-j"),
        ("RUSTC_WRAPPER", "flui"),
        (RECORD_VARIABLE, "record.json"),
    ]);
    let compile_command = CompileCommand::of(
        OsStr::new("rustc"),
        &image,
        PathBuf::from("/app"),
        variables.clone(),
    )
    .expect("the image's compile is recorded");
    assert_eq!(
        compile_command.env,
        vec![("CARGO_PKG_NAME".to_owned(), "app".to_owned())]
    );
    assert_eq!(compile_command.directory(), Path::new("/app"));

    let dependency = args(&["--crate-name", "member", "--cfg", "flui_dev_reload"]);
    assert_eq!(
        CompileCommand::of(
            OsStr::new("rustc"),
            &dependency,
            PathBuf::from("/app"),
            variables.clone()
        ),
        None,
        "a compile without the image's cfg"
    );
    let named = args(&["--crate-name", "flui_dev_image", "--cfg", "flui_dev_reload"]);
    assert_eq!(
        CompileCommand::of(
            OsStr::new("rustc"),
            &named,
            PathBuf::from("/app"),
            variables.clone()
        ),
        None,
        "the cfg's name as another flag's value"
    );
    let missing = args(&["@/a/file/cargo/deleted"]);
    assert_eq!(
        CompileCommand::of(
            OsStr::new("rustc"),
            &missing,
            PathBuf::from("/app"),
            variables.clone()
        ),
        None,
        "an argument file that cannot be read"
    );
    let mut with_script = variables;
    with_script.extend(env(&[("OUT_DIR", "/app/target/build/app-1/out")]));
    assert_eq!(
        CompileCommand::of(
            OsStr::new("rustc"),
            &image,
            PathBuf::from("/app"),
            with_script
        ),
        None,
        "the compile of a package with a build script"
    );
}

/// An argument file holds Unicode alone, so a compile with a program, an argument or a variable
/// that is not Unicode is left to cargo.
#[cfg(unix)]
#[test]
fn a_compile_that_is_not_unicode_is_not_recorded() {
    use std::os::unix::ffi::OsStringExt as _;

    let raw = || OsString::from_vec(vec![b'a', 0xff]);
    let image = args(&["--cfg", "flui_dev_image"]);
    let variables = env(&[("CARGO_PKG_NAME", "app")]);
    let mut raw_argument = image.clone();
    raw_argument.push(raw());
    let cases = [
        ("program", raw(), image.clone(), variables.clone()),
        ("argument", OsString::from("rustc"), raw_argument, variables),
        (
            "variable's name",
            OsString::from("rustc"),
            image.clone(),
            vec![(raw(), OsString::from("app"))],
        ),
        (
            "variable's value",
            OsString::from("rustc"),
            image,
            vec![(OsString::from("CARGO_PKG_NAME"), raw())],
        ),
    ];
    for (case, program, args, env) in cases {
        assert_eq!(
            CompileCommand::of(&program, &args, PathBuf::from("/app"), env),
            None,
            "{case}"
        );
    }
}

/// rustc's messages are read as cargo reads them: each diagnostic's rendered text and each line
/// that is not a message reach the terminal, the errors are kept, and the artifacts are listed by
/// kind; a diagnostic this read cannot parse is passed on as text and the read goes on.
#[test]
fn the_compiles_messages_reach_the_terminal_and_its_errors_are_kept() {
    let error = serde_json::json!({
        "$message_type": "diagnostic", "message": "mismatched types", "code": null,
        "level": "error", "spans": [], "children": [],
        "rendered": "error[E0308]: mismatched types\n"
    });
    let lines = [
        "a linker's note".to_owned(),
        r#"{"$message_type":"diagnostic","message":"cut short"}"#.to_owned(),
        error.to_string(),
        r#"{"$message_type":"artifact","artifact":"deps/app.d","emit":"dep-info"}"#.to_owned(),
        r#"{"$message_type":"artifact","artifact":"deps/libapp.so","emit":"link"}"#.to_owned(),
    ];
    let mut terminal = Vec::new();
    let read = super::read_messages(lines.join("\n").as_bytes(), &mut terminal)
        .expect("the messages read");
    let terminal = String::from_utf8(terminal).expect("text");
    assert!(
        terminal.contains("a linker's note")
            && terminal.contains("cut short")
            && terminal.contains("error[E0308]: mismatched types"),
        "{terminal}"
    );
    assert_eq!(read.errors.kept().len(), 1);
    assert_eq!(
        read.artifacts,
        vec![
            ("dep-info".to_owned(), PathBuf::from("deps/app.d")),
            ("link".to_owned(), PathBuf::from("deps/libapp.so")),
        ]
    );
}

/// A record is written whole, readable by its owner alone, and read once: the next build that
/// records nothing (an image cargo found fresh) leaves no record behind.
#[test]
fn a_record_is_read_once() {
    let dir = tempfile::tempdir().expect("a directory");
    let record = dir.path().join("record.json");
    let compile = CompileCommand::of(
        OsStr::new("rustc"),
        &args(&["--cfg", "flui_dev_image"]),
        dir.path().to_path_buf(),
        env(&[("CARGO_PKG_NAME", "app")]),
    )
    .expect("the image's compile");
    compile.write(&record).expect("write the record");
    // The record holds the build's environment: its owner alone reads it, and a partial file an
    // interrupted write left, whatever its mode, is replaced.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |file: &Path| {
            std::fs::metadata(file)
                .expect("the record")
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode(&record), 0o600);
        let partial = dir.path().join("record.json.partial");
        std::fs::write(&partial, "left").expect("a partial file");
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o644))
            .expect("readable by others");
        compile.write(&record).expect("write the record again");
        assert_eq!(mode(&record), 0o600);
    }
    assert_eq!(CompileCommand::take(&record).as_ref(), Some(&compile));
    assert!(!record.exists(), "the record is removed once read");
    assert_eq!(CompileCommand::take(&record), None);
    assert!(
        compile.write(&dir.path().join("gone/record.json")).is_err(),
        "a record that cannot be written says so"
    );
}

/// The source of the image the compile below builds: an export under the image's `cfg`.
const LIBRARY: &str =
    "#[cfg(flui_dev_image)]\n#[unsafe(no_mangle)]\npub extern \"C\" fn flui_image_entry() {}\n";

/// The compile of a crate `app` in `dir` whose image exports the entry, recorded through an
/// argument file as cargo hands one over on Windows, which is deleted once recorded, as cargo
/// deletes it; and the directory the compile writes to.
pub(crate) fn recorded_compile(dir: &Path) -> (CompileCommand, PathBuf) {
    let app = dir.join("app");
    std::fs::create_dir_all(app.join("src")).expect("the sources");
    std::fs::write(app.join("src/lib.rs"), LIBRARY).expect("the library");
    let out = app.join("target/host/debug/deps");
    std::fs::create_dir_all(&out).expect("the output directory");
    let argfile = dir.join("rustc-args");
    let lines = [
        "--crate-name",
        "app",
        "--edition=2024",
        "src/lib.rs",
        "--crate-type",
        "cdylib",
        "--error-format=json",
        "--json=artifacts",
        "--emit=dep-info,link",
        "--cfg",
        "flui_dev_image",
        "-C",
        "extra-filename=-0123",
    ];
    std::fs::write(&argfile, lines.join("\n")).expect("the argument file");
    let mut at = OsString::from("@");
    at.push(&argfile);
    // The output directory is given on the command line, beside the file.
    let given = [
        at,
        OsString::from("--out-dir"),
        out.clone().into_os_string(),
    ];
    let variables = std::env::vars_os().filter(|(name, _)| name != "OUT_DIR");
    let compile = CompileCommand::of(OsStr::new("rustc"), &given, app, variables)
        .expect("the compile names the image's cfg in its argument file");
    std::fs::remove_file(&argfile).expect("cargo deletes the argument file");
    (compile, out)
}

/// A recorded compile runs again once cargo has deleted its argument file: it writes the image
/// and the dependency information that names what it read. An error in the edited source is
/// reported where it is; a compile that fails without an error, and a build that holds cargo's
/// lock on the output directory, leave the image to
/// cargo.
#[test]
fn a_recorded_compile_runs_again_without_its_argument_file() {
    let dir = tempfile::tempdir().expect("a directory");
    let (compile, out) = recorded_compile(dir.path());
    let app = dir.path().join("app");
    let scratch = dir.path().join("scratch");
    std::fs::create_dir(&scratch).expect("the scratch directory");

    let CompileReplayOutcome::Built { image, dep_info } = compile.run(&scratch) else {
        panic!("the compile builds the image");
    };
    assert!(
        image.starts_with(&out)
            && image
                .to_string_lossy()
                .ends_with(std::env::consts::DLL_SUFFIX),
        "the image rustc wrote: {}",
        image.display()
    );
    let dep_info = dep_info.expect("rustc names the dependency information");
    let dep_info = std::fs::read_to_string(&dep_info).expect("its dependencies");
    assert!(dep_info.contains("src/lib.rs"), "{dep_info}");

    std::fs::write(
        app.join("src/lib.rs"),
        format!("{LIBRARY}pub fn broken() -> u32 {{\n    \"\"\n}}\n"),
    )
    .expect("an edit with an error");
    let CompileReplayOutcome::Failed(errors) = compile.run(&scratch) else {
        panic!("the edit does not build");
    };
    let [error] = errors.kept() else {
        panic!("one error: {:?}", errors.kept());
    };
    let location = error.location.as_ref().expect("the error's location");
    assert_eq!(
        (location.file.as_str(), location.line),
        ("src/lib.rs", 5),
        "{error:?}"
    );

    // A compile that fails without reporting an error, as a killed one does, leaves the image to
    // cargo, which says why.
    #[cfg(unix)]
    {
        let silent = CompileCommand {
            program: "false".to_owned(),
            ..compile.clone()
        };
        assert!(
            matches!(silent.run(&scratch), CompileReplayOutcome::Unavailable(why) if why.contains("no error")),
            "a failure without an error leaves the image to cargo"
        );
    }

    let lock = std::fs::File::create(app.join("target/host/debug/.cargo-lock"))
        .expect("cargo's lock file");
    lock.lock().expect("hold cargo's lock");
    assert!(
        matches!(compile.run(&scratch), CompileReplayOutcome::Unavailable(_)),
        "a held lock leaves the image to cargo"
    );
}

/// An author's own rustc wrapper, which the image's build would replace, is found where cargo
/// reads it: `RUSTC_WRAPPER`, then `CARGO_BUILD_RUSTC_WRAPPER`, then the nearest configuration
/// that names one, an empty value naming none.
#[test]
fn an_authored_rustc_wrapper_is_read_as_cargo_reads_it() {
    let config = |wrapper: &str| -> toml::Table {
        format!("[build]\nrustc-wrapper = {wrapper:?}\n")
            .parse()
            .expect("TOML")
    };
    let sccache = config("sccache");
    let cleared = config("");
    let unrelated: toml::Table = "[build]\njobs = 2\n".parse().expect("TOML");
    let elsewhere: toml::Table = "[net]\noffline = true\n".parse().expect("TOML");
    // Each case's one variable, its configuration files nearest first, and whether it names one.
    let cases = [
        ("nothing", None, vec![unrelated.clone(), elsewhere], false),
        (
            "a configuration",
            None,
            vec![unrelated, sccache.clone()],
            true,
        ),
        (
            "a nearer empty configuration",
            None,
            vec![cleared.clone(), sccache.clone()],
            false,
        ),
        (
            "the variable",
            Some(("RUSTC_WRAPPER", "sccache")),
            Vec::new(),
            true,
        ),
        (
            "an empty variable over a configuration",
            Some(("RUSTC_WRAPPER", "")),
            vec![sccache.clone()],
            false,
        ),
        (
            "cargo's build variable",
            Some(("CARGO_BUILD_RUSTC_WRAPPER", "sccache")),
            vec![cleared],
            true,
        ),
        (
            "an empty build variable over a configuration",
            Some(("CARGO_BUILD_RUSTC_WRAPPER", "")),
            vec![sccache],
            false,
        ),
    ];
    for (case, variable, configs, authored) in cases {
        let var = |name: &str| {
            variable
                .filter(|(set, _)| *set == name)
                .map(|(_, value)| OsString::from(value))
        };
        assert_eq!(authored_wrapper(var, &configs), authored, "{case}");
    }
}

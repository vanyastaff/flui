//! `flui inspect`: it finds the running app, builds the inspector from the FLUI the project
//! depends on, and tells it where the app is.
//!
//! The FLUI of these projects is a stand-in: a `flui-view` that holds nothing, and an inspector
//! that writes down how it was started. The window itself is tested in `tools/flui-inspector`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flui_driver::Endpoint;
use flui_driver::session::{Credentials, FILE_NAME};
use tempfile::TempDir;

/// The stand-in inspector: its arguments, its input and what of the agent is in its environment.
const INSPECTOR: &str = r#"
fn main() {
    let mut told = String::new();
    let session = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if session.ends_with(" -") {
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut told).unwrap();
    }
    let served = std::env::var_os("FLUI_AGENT_ENDPOINT").is_some();
    println!("started with {session}, told {told:?}, serves an agent: {served}");
    std::process::exit(if session.contains("fails") { 3 } else { 0 });
}
"#;

/// Writes the package `name` into `dir`, with the rest of its manifest and its one source file.
fn package(dir: &Path, name: &str, rest: &str, file: &str, source: &str) {
    std::fs::create_dir_all(dir.join("src")).expect("a directory");
    let manifest = format!("[package]\nname = \"{name}\"\nedition = \"2024\"\n{rest}");
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("a manifest");
    std::fs::write(dir.join("src").join(file), source).expect("a source file");
}

/// A FLUI with an inspector beside it where `has_inspector`, and a project that depends on it.
fn project(has_inspector: bool) -> (TempDir, PathBuf) {
    let root = TempDir::new().expect("a directory");
    let flui = root.path().join("flui");
    package(
        &flui.join("crates/flui-view"),
        "flui-view",
        "",
        "lib.rs",
        "",
    );
    if has_inspector {
        let tool = flui.join("tools/flui-inspector");
        package(
            &tool,
            "flui-inspector",
            "[workspace]\n",
            "main.rs",
            INSPECTOR,
        );
    }
    let app = root.path().join("app");
    let needs =
        "[workspace]\n[dependencies]\nflui-view = { path = \"../flui/crates/flui-view\" }\n";
    package(&app, "app", needs, "lib.rs", "");
    (root, app)
}

/// `flui inspect` in `dir`, with no app in the environment.
fn inspect(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flui"));
    command
        .current_dir(dir)
        .env_remove("FLUI_AGENT_ENDPOINT")
        .env_remove("FLUI_AGENT_TOKEN")
        .env_remove("CARGO_TARGET_DIR")
        .arg("inspect");
    command
}

/// Runs `command`: what it did, and everything it wrote.
fn run(command: &mut Command) -> (Output, String) {
    let output = command.output().expect("flui runs");
    let said = [&output.stdout[..], &output.stderr[..]].concat();
    (output, String::from_utf8_lossy(&said).into_owned())
}

/// Writes the session of a running app where `flui run --agent` does.
fn write_session(path: &Path) {
    std::fs::create_dir_all(path.parent().expect("a file")).expect("a directory");
    let session = Credentials {
        endpoint: Endpoint::Local("the-app".to_owned()),
        token: "t".repeat(32),
        pid: std::process::id(),
        run: None,
    };
    let bytes = serde_json::to_vec(&session).expect("a session is JSON");
    std::fs::write(path, bytes).expect("a session file");
}

#[test]
fn with_no_app_running_nothing_is_built() {
    let (_root, app) = project(true);
    let (output, said) = run(&mut inspect(&app));
    assert!(!output.status.success());
    assert!(said.contains("no running FLUI app found"), "{said}");
    assert!(!app.join("target").exists(), "it built something: {said}");
}

/// The inspector reads the file itself, each time the app starts anew.
#[test]
fn the_inspector_is_told_the_session_file_of_the_project() {
    let (_root, app) = project(true);
    let session = app.join("target").join(FILE_NAME);
    write_session(&session);
    let (output, said) = run(&mut inspect(&app));
    assert!(output.status.success(), "{said}");
    let told = said
        .split_once("started with --session ")
        .and_then(|(_, rest)| rest.split_once(", told \"\""))
        .map_or_else(|| panic!("{said}"), |(file, _)| Path::new(file));
    // The inspector runs in another directory. One file has several names where a directory is a
    // link, and on Windows.
    assert!(told.is_absolute(), "{said}");
    assert_eq!(
        told.canonicalize().expect("the file it was told"),
        session.canonicalize().expect("a session file"),
        "{said}"
    );
    assert!(app.join("target/flui-inspector").is_dir(), "{said}");
}

/// The app the environment names is handed on where only the inspector reads it, and not in its
/// environment: an inspector is a FLUI app, and would serve an agent of its own there.
#[test]
fn an_app_of_the_environment_is_handed_on_in_private() {
    let (_root, app) = project(true);
    let token = "s".repeat(32);
    let (output, said) = run(inspect(&app)
        .env("FLUI_AGENT_ENDPOINT", "env-app")
        .env("FLUI_AGENT_TOKEN", &token));
    assert!(output.status.success(), "{said}");
    assert!(said.contains("started with --session -, told"), "{said}");
    assert!(said.contains(&token) && said.contains("env-app"), "{said}");
    assert!(said.contains("serves an agent: false"), "{said}");
}

#[test]
fn an_inspector_that_fails_fails_the_command() {
    let (_root, app) = project(true);
    write_session(&app.join("fails.json"));
    let (output, said) = run(inspect(&app).args(["--session", "fails.json"]));
    assert!(!output.status.success());
    assert!(
        said.contains("the inspector failed with exit code 3"),
        "{said}"
    );
}

#[test]
fn a_flui_without_its_sources_has_no_inspector() {
    let (_root, app) = project(false);
    write_session(&app.join("target").join(FILE_NAME));
    let (output, said) = run(&mut inspect(&app));
    assert!(!output.status.success());
    assert!(
        said.contains("depend on `flui` by `git` or `path`"),
        "{said}"
    );
}

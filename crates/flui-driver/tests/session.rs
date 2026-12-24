//! How a client finds the app a `flui run --agent` started: by the session file the run keeps in
//! the target directory of its project.

use std::path::Path;

use flui_driver::Endpoint;
use flui_driver::session::{Credentials, FILE_NAME, FindError, find_file};

/// The session of an app that answers at `endpoint`, written by process `pid`.
fn write_session(target: &Path, endpoint: Endpoint, pid: u32) -> Credentials {
    let credentials = Credentials {
        endpoint,
        token: "t".repeat(32),
        pid,
        run: None,
    };
    std::fs::create_dir_all(target).expect("a target directory");
    let bytes = serde_json::to_vec(&credentials).expect("credentials are JSON");
    std::fs::write(target.join(FILE_NAME), bytes).expect("a file");
    credentials
}

#[test]
fn the_nearest_target_directory_above_names_the_app_unless_one_is_told() {
    let project = tempfile::tempdir().expect("a project");
    let nested = project.path().join("crates").join("app").join("src");
    std::fs::create_dir_all(&nested).expect("a nested directory");
    assert_eq!(find_file(&nested, None), None);

    let here = Endpoint::Local("here".into());
    let written = write_session(&project.path().join("target"), here, 7);
    let found = find_file(&nested, None).expect("the project's file");
    assert_eq!(Credentials::read(&found).expect("a session"), written);

    // With a target directory of its own a project keeps its file there, and nowhere else.
    let elsewhere = tempfile::tempdir().expect("a target directory");
    assert_eq!(find_file(&nested, Some(elsewhere.path())), None);
    write_session(elsewhere.path(), Endpoint::Local("there".into()), 8);
    let found = find_file(&nested, Some(elsewhere.path())).expect("that directory's file");
    assert_eq!(found, elsewhere.path().join(FILE_NAME));
}

/// The form other versions of `flui` write and read.
#[test]
fn a_session_file_says_where_the_app_answers_and_who_may_ask() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join(FILE_NAME);
    let text = r#"{ "endpoint": { "local": "app.sock" }, "token": "abc", "pid": 7, "later": 1 }"#;
    std::fs::write(&path, text).expect("a file");
    let read = Credentials::read(&path).expect("a session");
    assert_eq!(read.endpoint, Endpoint::Local("app.sock".into()));
    assert_eq!(
        (read.token.as_str(), read.pid, &read.run),
        ("abc", 7, &None)
    );
    assert!(
        !format!("{read:?}").contains("abc"),
        "the token stays out of a log"
    );
    assert!(Credentials::is_of(&path, 7));
    assert!(!Credentials::is_of(&path, 8));

    std::fs::remove_file(&path).expect("the file is there");
    let refused = Credentials::read(&path).expect_err("no file");
    assert!(matches!(refused, FindError::Missing { .. }), "{refused}");

    std::fs::write(&path, "{}").expect("a file");
    let refused = Credentials::read(&path).expect_err("no session");
    assert!(matches!(refused, FindError::Malformed { .. }), "{refused}");
}

/// A pipe in the file's place neither holds the reader nor is read.
#[cfg(unix)]
#[test]
fn a_session_file_is_a_regular_file() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join(FILE_NAME);
    let made = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .expect("mkfifo");
    assert!(made.success(), "{made}");
    let refused = Credentials::read(&path).expect_err("a pipe");
    assert!(
        refused.to_string().contains("not a regular file"),
        "{refused}"
    );
}

/// Whoever took the port of a run that was killed is not told its token.
#[cfg(unix)]
#[test]
fn a_forwarded_session_ends_with_its_run() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join(FILE_NAME);
    let port = || Endpoint::Forwarded(([127, 0, 0, 1], 9).into());
    write_session(dir.path(), port(), std::process::id());
    Credentials::read(&path).expect("its run goes on");

    let mut run = std::process::Command::new("true")
        .spawn()
        .expect("a process");
    run.wait().expect("it ends");
    write_session(dir.path(), port(), run.id());
    let refused = Credentials::read(&path).expect_err("its run ended");
    assert!(
        matches!(refused, FindError::RunEnded { pid, .. } if pid == run.id()),
        "{refused}"
    );
}

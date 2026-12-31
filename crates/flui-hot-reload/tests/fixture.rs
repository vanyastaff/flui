//! Cdylibs the tests compile from source with the toolchain that builds them, so a fixture
//! shares the ABI token of the package under test.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn bounded_output(mut command: Command, timeout: Duration) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn fixture process");
    let deadline = Instant::now() + timeout;
    while child.try_wait().expect("fixture status").is_none() {
        if Instant::now() >= deadline {
            child.kill().expect("kill timed-out fixture");
            let output = child.wait_with_output().expect("reap fixture");
            panic!("the fixture exceeded its deadline: {output:?}");
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: std waits for a process without a limit or not at all"
        )]
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().expect("fixture output")
}

pub(crate) fn compile_fixture(directory: &Path, name: &str, source: &str) -> std::path::PathBuf {
    let source_path = directory.join(format!("{name}.rs"));
    let library = directory.join(format!("{name}.{}", std::env::consts::DLL_EXTENSION));
    std::fs::write(
        &source_path,
        source.replace("TOKEN", &flui_hot_reload::abi_token().to_string()),
    )
    .expect("write actual dynamic fixture");
    let mut command = Command::new("rustc");
    command
        .args(["--edition=2024", "--crate-type=cdylib"])
        .arg(&source_path)
        .arg("-o")
        .arg(&library);
    let output = bounded_output(command, Duration::from_secs(60));
    assert!(
        output.status.success(),
        "fixture compilation failed: {output:?}"
    );
    library
}

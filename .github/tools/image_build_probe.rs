//! A `RUSTC_WRAPPER` for the reload timing job: it runs every rustc call as asked and, for the
//! image build of `flui run` (the call that carries `--cfg flui_dev_image`), records rustc's own
//! time passes and how long the build takes again without incremental compilation, with
//! `rust-lld` in place of the platform linker, without debug information and without a PDB.
//! The variants write to a directory of their own, so the build the run loads is the first one.
//! Everything it records goes to the file `FLUI_IMAGE_PROBE_LOG` names, one line per call first.

use std::ffi::OsString;
use std::io::Write as _;
use std::process::{Command, ExitCode};
use std::time::Instant;

fn record(line: &str) {
    let Some(path) = std::env::var_os("FLUI_IMAGE_PROBE_LOG") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

fn code(status: std::process::ExitStatus) -> ExitCode {
    ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1))
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let rustc = args.next().expect("cargo names rustc");
    let given: Vec<OsString> = args.collect();
    // On Windows cargo hands a long command line over in an argument file, one argument a line.
    let mut args = Vec::new();
    for arg in &given {
        match arg.to_str().and_then(|arg| arg.strip_prefix('@')) {
            Some(file) => match std::fs::read_to_string(file) {
                Ok(text) => args.extend(text.lines().map(OsString::from)),
                Err(_) => args.push(arg.clone()),
            },
            None => args.push(arg.clone()),
        }
    }
    let crate_name = args
        .iter()
        .position(|arg| arg == "--crate-name")
        .and_then(|at| args.get(at + 1))
        .map_or_else(|| "?".to_owned(), |name| name.to_string_lossy().into_owned());
    // Cargo asks rustc for its file names under the crate name `___`: not a build.
    let image = crate_name != "___"
        && args.iter().any(|arg| arg.to_string_lossy().contains("flui_dev_image"))
        && args.iter().any(|arg| arg == "cdylib");
    if !image {
        let started = Instant::now();
        let status = Command::new(&rustc).args(&given).status().expect("run rustc");
        record(&format!("call {crate_name}: {} ms", started.elapsed().as_millis()));
        return code(status);
    }
    let started = Instant::now();
    let output = Command::new(&rustc)
        .args(&given)
        .arg("-Ztime-passes")
        .env("RUSTC_BOOTSTRAP", "1")
        .output()
        .expect("run rustc");
    let _ = std::io::stdout().write_all(&output.stdout);
    let elapsed = started.elapsed().as_millis();
    // rustc's time passes come before its JSON diagnostics: pass only the diagnostics on.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut passes = String::new();
    for line in stderr.lines() {
        if line.starts_with('{') {
            eprintln!("{line}");
        } else {
            passes.push_str(line);
            passes.push('\n');
        }
    }
    record(&format!(
        "image {crate_name}: {elapsed} ms (incremental as configured, as the run builds it)\n{passes}args: {args:?}"
    ));

    // The same call into a directory of its own, without the incremental session.
    let mut plain = Vec::new();
    let mut rest = args.iter();
    let out = std::env::temp_dir().join(format!("flui-image-probe-{}", std::process::id()));
    std::fs::create_dir_all(&out).expect("the probe's directory");
    while let Some(arg) = rest.next() {
        if arg == "--out-dir" {
            rest.next();
            plain.push(OsString::from("--out-dir"));
            plain.push(out.clone().into_os_string());
        } else if arg == "-C" {
            let value = rest.next().expect("a value after -C");
            if !value.to_string_lossy().starts_with("incremental=") {
                plain.push(arg.clone());
                plain.push(value.clone());
            }
        } else if !arg.to_string_lossy().starts_with("-Cincremental=") {
            plain.push(arg.clone());
        }
    }
    // Handed over as cargo hands it, in an argument file, which a long line needs on Windows.
    let argfile = out.join("args");
    let lines: Vec<String> = plain.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    std::fs::write(&argfile, lines.join("\n")).expect("the probe's argument file");
    let mut at = OsString::from("@");
    at.push(&argfile);
    let plain = [at];
    let variants: [(&str, &[&str]); 6] = [
        ("not incremental", &[]),
        ("not incremental, rust-lld", &["-Clinker=rust-lld"]),
        ("not incremental, no debug information", &["-Cdebuginfo=0"]),
        ("not incremental, no PDB", &["-Cstrip=debuginfo"]),
        (
            "not incremental, rust-lld, no debug information, no PDB",
            &["-Clinker=rust-lld", "-Cdebuginfo=0", "-Cstrip=debuginfo"],
        ),
        ("not incremental, time passes", &["-Ztime-passes"]),
    ];
    for (name, extra) in variants {
        for round in 0..2 {
            let started = Instant::now();
            let run = Command::new(&rustc)
                .args(&plain)
                .args(extra)
                .env("RUSTC_BOOTSTRAP", "1")
                .output()
                .expect("run rustc");
            let elapsed = started.elapsed().as_millis();
            let mut line = format!("variant {elapsed} ms ({name}, round {round}): {}", run.status);
            if !run.status.success() || name.contains("time passes") {
                line.push('\n');
                line.push_str(&String::from_utf8_lossy(&run.stderr));
            }
            record(&line);
        }
    }
    let _ = std::fs::remove_dir_all(&out);
    code(output.status)
}

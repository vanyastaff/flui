//! A `RUSTC_WRAPPER` for the reload timing job: it runs every rustc call as asked and, for the
//! image build of `flui run` (the call that carries `--cfg flui_dev_image`), prints rustc's own
//! time passes and how long the build takes again without incremental compilation, with
//! `rust-lld` in place of the platform linker, without debug information and without a PDB.
//! The variants write to a directory of their own, so the build the run loads is the first one.

use std::ffi::OsString;
use std::process::{Command, ExitCode};
use std::time::Instant;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let rustc = args.next().expect("cargo names rustc");
    let args: Vec<OsString> = args.collect();
    if !args.iter().any(|arg| arg == "flui_dev_image") {
        let status = Command::new(&rustc).args(&args).status().expect("run rustc");
        return ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1));
    }
    let started = Instant::now();
    let status = Command::new(&rustc)
        .args(&args)
        .arg("-Ztime-passes")
        .env("RUSTC_BOOTSTRAP", "1")
        .status()
        .expect("run rustc");
    eprintln!("probe: image build {} ms (incremental, as the run builds it)", started.elapsed().as_millis());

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
    let variants: [(&str, &[&str]); 5] = [
        ("not incremental", &[]),
        ("not incremental, rust-lld", &["-Clinker=rust-lld"]),
        ("not incremental, no debug information", &["-Cdebuginfo=0"]),
        ("not incremental, no PDB", &["-Cstrip=debuginfo"]),
        (
            "not incremental, rust-lld, no debug information, no PDB",
            &["-Clinker=rust-lld", "-Cdebuginfo=0", "-Cstrip=debuginfo"],
        ),
    ];
    for (name, extra) in variants {
        for round in 0..2 {
            let started = Instant::now();
            let output = Command::new(&rustc)
                .args(&plain)
                .args(extra)
                .output()
                .expect("run rustc");
            eprintln!(
                "probe: image build {} ms ({name}, round {round}): {}",
                started.elapsed().as_millis(),
                output.status
            );
            if !output.status.success() {
                eprintln!("{}", String::from_utf8_lossy(&output.stderr));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&out);
    ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1))
}

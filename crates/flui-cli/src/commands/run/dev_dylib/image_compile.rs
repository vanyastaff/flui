//! The image's compile, run again without cargo between two builds of the development dylib
//! (ADR-0394 §1).
//!
//! An image built through `cargo rustc` waits most of a second before rustc starts: cargo loads
//! the workspace and checks the fingerprint of every unit the image's graph holds, several hundred
//! for an application on the facade, and finds each one fresh, since an edit the image serves
//! changes the library's sources alone. So the image's cargo build names `flui` itself as cargo's
//! `RUSTC_WRAPPER`. Run with [`RECORD_VARIABLE`] set, `flui` is that wrapper ([`wrap`]): it runs
//! the command cargo hands it unchanged and, for the one compile that carries the image's `cfg`,
//! writes the command, its working directory and its environment to the file the variable names.
//! The next edit of the library's sources runs that command again ([`Recorded::run`]), with
//! the same arguments and environment, under the lock cargo takes on the same directory, and
//! reads rustc's messages as cargo would have read them.
//!
//! What cargo would have done beside the compile, and the command does not:
//!
//! - run the package's build script again, which cargo does on any change of the package: a
//!   compile whose environment holds `OUT_DIR`, which cargo sets only for a package with a build
//!   script, is not recorded;
//! - notice a change of a file cargo reads for the package (a manifest, the lock file, the build
//!   script, a `.cargo` configuration) or of a crate outside the library's sources: the
//!   session builds the dylib again for those, through cargo, and the record goes with the dylib;
//! - copy the image to the profile's directory: the run stages the file rustc wrote.
//!
//! An author's own `RUSTC_WRAPPER` or `build.rustc-wrapper` would be replaced by this one, so
//! such a project's images build through cargo every time ([`authored_wrapper`]). A workspace
//! wrapper (`RUSTC_WORKSPACE_WRAPPER`) is part of the command cargo hands over, and runs again
//! with it.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flui_protocol::overlay::Diagnostics;
use serde::{Deserialize, Serialize};

use super::IMAGE_CFG;
use crate::build::util::cargo_messages;

/// The variable that makes `flui` cargo's rustc wrapper, naming the file the image's compile is
/// recorded in.
pub(crate) const RECORD_VARIABLE: &str = "FLUI_RUN_RECORD_IMAGE_COMPILE";

/// The variables the recorded environment leaves out: the wrapper's own, which cargo or the run
/// set for the build that recorded it, and cargo's jobserver, which ends with that build.
const UNRECORDED: [&str; 5] = [
    RECORD_VARIABLE,
    "RUSTC_WRAPPER",
    "CARGO_MAKEFLAGS",
    "MAKEFLAGS",
    "MFLAGS",
];

/// The variable cargo sets for the compile of a package that has a build script.
const BUILD_SCRIPT_OUTPUT: &str = "OUT_DIR";

/// The lock cargo holds on a profile's output directory while it builds there.
const CARGO_LOCK: &str = ".cargo-lock";

/// The image's compile as cargo ran it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Recorded {
    /// The program cargo ran: rustc, or a workspace wrapper whose first argument is rustc.
    program: String,
    /// Its arguments, each as given or, for an argument file cargo wrote (`@file`, which cargo
    /// deletes once the compile ends), the arguments the file held.
    args: Vec<Argument>,
    /// The directory it ran in.
    cwd: PathBuf,
    /// Its environment, but the [`UNRECORDED`] variables.
    env: Vec<(String, String)>,
}

/// One argument of a recorded compile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Argument {
    /// An argument given on the command line.
    Plain(String),
    /// The arguments of an argument file, one per line, which a run writes to a file again.
    File(Vec<String>),
}

/// What running a recorded compile came to.
#[derive(Debug)]
pub(crate) enum Replayed {
    /// The compile wrote `image`, and `dep_info`, the dependency information that names the files
    /// it read, when rustc reported one.
    Built {
        image: PathBuf,
        dep_info: Option<PathBuf>,
    },
    /// The compile failed with these errors, which it has printed.
    Failed(Diagnostics),
    /// The compile could not run, or failed without reporting an error (killed, or a crash
    /// before its first message), for this reason: the image builds through cargo.
    Unavailable(String),
}

impl Recorded {
    /// The compile of `program` with `args` as this process runs it, when it is the image's: its
    /// arguments, an argument file's included, name the image's `cfg`. `None` for any other
    /// compile, for one whose package has a build script, and for an argument or a variable that
    /// is not Unicode, which an argument file cannot hold.
    pub(crate) fn of(
        program: &OsStr,
        args: &[OsString],
        cwd: PathBuf,
        env: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Option<Self> {
        let args = args
            .iter()
            .map(|arg| {
                let arg = arg.to_str()?;
                match arg.strip_prefix('@') {
                    Some(file) => {
                        let text = std::fs::read_to_string(cwd.join(file)).ok()?;
                        Some(Argument::File(text.lines().map(str::to_owned).collect()))
                    }
                    None => Some(Argument::Plain(arg.to_owned())),
                }
            })
            .collect::<Option<Vec<Argument>>>()?;
        let mut env = env
            .into_iter()
            .map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect::<Option<Vec<(String, String)>>>()?;
        if env.iter().any(|(name, _)| name == BUILD_SCRIPT_OUTPUT) {
            return None;
        }
        env.retain(|(name, _)| !UNRECORDED.contains(&name.as_str()));
        let compile = Self {
            program: program.to_str()?.to_owned(),
            args,
            cwd,
            env,
        };
        let flat = compile.flat_args();
        flat.windows(2)
            .any(|pair| pair[0] == "--cfg" && pair[1] == IMAGE_CFG)
            .then_some(compile)
    }

    /// Writes the compile to `record`, whole or not at all. The environment it holds can carry
    /// the author's credentials, so on Unix the file is created readable by its owner alone, before
    /// a byte of it is written.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub(crate) fn write(&self, record: &Path) -> std::io::Result<()> {
        let text = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        let mut partial = record.as_os_str().to_owned();
        partial.push(".partial");
        let partial = PathBuf::from(partial);
        // A partial file an interrupted write left keeps the mode it was created with.
        let _ = std::fs::remove_file(&partial);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&partial)?.write_all(&text)?;
        std::fs::rename(&partial, record)
    }

    /// The compile recorded in `record`, which is removed: `None` when the build recorded none,
    /// having found the image fresh or compiled no image.
    pub(crate) fn take(record: &Path) -> Option<Self> {
        let text = std::fs::read(record).ok()?;
        let _ = std::fs::remove_file(record);
        serde_json::from_slice::<Self>(&text).ok()
    }

    /// The directory the compile runs in, which the relative names of its dependency information
    /// are taken in.
    pub(crate) fn directory(&self) -> &Path {
        &self.cwd
    }

    /// Every argument, an argument file's in its place.
    fn flat_args(&self) -> Vec<&str> {
        self.args
            .iter()
            .flat_map(|arg| match arg {
                Argument::Plain(arg) => std::slice::from_ref(arg),
                Argument::File(args) => args.as_slice(),
            })
            .map(String::as_str)
            .collect()
    }

    /// The directory the compile writes its outputs to (`--out-dir`), in the working directory.
    fn out_dir(&self) -> Option<PathBuf> {
        let args = self.flat_args();
        args.windows(2)
            .find(|pair| pair[0] == "--out-dir")
            .map(|pair| self.cwd.join(pair[1]))
    }

    /// Runs the compile again, its argument files written to `scratch`, and answers what it came
    /// to. It runs under the lock cargo takes on the profile's output directory the compile writes
    /// to; a build that holds it, another run's, leaves the image to cargo, which waits.
    pub(crate) fn run(&self, scratch: &Path) -> Replayed {
        let Some(lock) = self
            .out_dir()
            .and_then(|out| out.parent().map(|profile| profile.join(CARGO_LOCK)))
        else {
            return Replayed::Unavailable("the compile names no output directory".to_owned());
        };
        let lock = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
        {
            Ok(file) => file,
            Err(error) => {
                return Replayed::Unavailable(format!(
                    "could not open {}: {error}",
                    lock.display()
                ));
            }
        };
        if let Err(error) = lock.try_lock() {
            return Replayed::Unavailable(format!("cargo holds the build directory: {error}"));
        }
        let mut command = Command::new(&self.program);
        for (index, arg) in self.args.iter().enumerate() {
            match arg {
                Argument::Plain(arg) => {
                    command.arg(arg);
                }
                Argument::File(args) => {
                    let file = scratch.join(format!("image-compile-{index}.args"));
                    if let Err(error) = std::fs::write(&file, args.join("\n")) {
                        return Replayed::Unavailable(format!(
                            "could not write {}: {error}",
                            file.display()
                        ));
                    }
                    let mut arg = OsString::from("@");
                    arg.push(&file);
                    command.arg(arg);
                }
            }
        }
        command
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::from(std::io::stderr()))
            .stderr(Stdio::piped());
        let mut rustc = match command.spawn() {
            Ok(rustc) => rustc,
            Err(error) => {
                return Replayed::Unavailable(format!("could not run {}: {error}", self.program));
            }
        };
        let stderr = rustc
            .stderr
            .take()
            .expect("BUG: the compile's stderr is piped above");
        let read = read_messages(BufReader::new(stderr), &mut std::io::stderr());
        let status = rustc.wait();
        drop(lock);
        match (read, status) {
            (Ok(read), Ok(status)) if status.success() => {
                let suffix = std::env::consts::DLL_SUFFIX;
                let emitted = |kind: &'static str| {
                    read.artifacts
                        .iter()
                        .filter(move |(emit, _)| emit == kind)
                        .map(move |(_, file)| self.cwd.join(file))
                };
                match emitted("link").find(|file| file.to_string_lossy().ends_with(suffix)) {
                    Some(image) => Replayed::Built {
                        image,
                        dep_info: emitted("dep-info").next(),
                    },
                    None => Replayed::Unavailable("the compile named no image".to_owned()),
                }
            }
            (Ok(read), Ok(status)) if read.errors.kept().is_empty() => Replayed::Unavailable(
                format!("the compile ended with {status} and reported no error"),
            ),
            (Ok(read), Ok(_)) => Replayed::Failed(read.errors),
            (Err(error), _) => {
                Replayed::Unavailable(format!("could not read the compile's messages: {error}"))
            }
            (_, Err(error)) => {
                Replayed::Unavailable(format!("could not wait for the compile: {error}"))
            }
        }
    }
}

/// What a compile's messages reported.
#[derive(Debug, Default)]
struct Messages {
    /// Its errors.
    errors: Diagnostics,
    /// The files its artifact notifications named, each with what it is (`link`, `dep-info`).
    artifacts: Vec<(String, PathBuf)>,
}

/// One line rustc writes with `--error-format=json`, as far as its kind and an artifact's file.
#[derive(Deserialize)]
struct Line {
    /// `diagnostic`, `artifact`, or another kind this read skips.
    #[serde(rename = "$message_type")]
    kind: Option<String>,
    /// An artifact notification's file.
    artifact: Option<PathBuf>,
    /// What an artifact notification's file is: `link` for the image, `dep-info` for what the
    /// compile read.
    emit: Option<String>,
}

/// Reads rustc's messages from `messages`, writing each diagnostic's rendered text, and each line
/// that is not a message, to `terminal`, as cargo's own read of them does
/// ([`cargo_messages::read`]).
fn read_messages(messages: impl BufRead, terminal: &mut impl Write) -> std::io::Result<Messages> {
    let mut read = Messages::default();
    for line in messages.lines() {
        let line = line?;
        let Ok(parsed) = serde_json::from_str::<Line>(&line) else {
            writeln!(terminal, "{line}")?;
            continue;
        };
        match parsed.kind.as_deref() {
            Some("diagnostic") => {
                let Ok(diagnostic) =
                    serde_json::from_str::<cargo_metadata::diagnostic::Diagnostic>(&line)
                else {
                    writeln!(terminal, "{line}")?;
                    continue;
                };
                if let Some(rendered) = &diagnostic.rendered {
                    terminal.write_all(rendered.as_bytes())?;
                }
                if let Some(error) = cargo_messages::compile_error(&diagnostic) {
                    read.errors.push(error);
                }
            }
            Some("artifact") => {
                if let (Some(emit), Some(file)) = (parsed.emit, parsed.artifact) {
                    read.artifacts.push((emit, file));
                }
            }
            _ => {}
        }
    }
    Ok(read)
}

/// Whether the author names a rustc wrapper of their own, which an image build's wrapper would
/// replace: `RUSTC_WRAPPER`, then `CARGO_BUILD_RUSTC_WRAPPER`, then the nearest
/// `build.rustc-wrapper` of `configs`, the cargo configuration of the build nearest first, as
/// cargo reads them; an empty value names none.
pub(crate) fn authored_wrapper(
    var: impl Fn(&str) -> Option<OsString>,
    configs: &[toml::Table],
) -> bool {
    if let Some(wrapper) = var("RUSTC_WRAPPER").or_else(|| var("CARGO_BUILD_RUSTC_WRAPPER")) {
        return !wrapper.is_empty();
    }
    configs
        .iter()
        .find_map(|config| config.get("build")?.get("rustc-wrapper"))
        .is_some_and(|wrapper| wrapper.as_str() != Some(""))
}

/// `flui` as cargo's rustc wrapper, with [`RECORD_VARIABLE`] naming `record`: runs the command
/// cargo hands it, this process's arguments, and records it when it is the image's compile. The
/// recording never changes the compile: a record that cannot be written leaves the next image to
/// cargo.
pub(crate) fn wrap(record: &Path) -> ! {
    let mut args = std::env::args_os().skip(1);
    let Some(program) = args.next() else {
        let _ = writeln!(
            std::io::stderr(),
            "error: {RECORD_VARIABLE} is set, and no compiler was named to run"
        );
        std::process::exit(101);
    };
    let args: Vec<OsString> = args.collect();
    if let Ok(cwd) = std::env::current_dir()
        && let Some(compile) = Recorded::of(&program, &args, cwd, std::env::vars_os())
    {
        let _ = compile.write(record);
    }
    let mut command = Command::new(&program);
    command.args(&args);
    #[cfg(unix)]
    let error = std::os::unix::process::CommandExt::exec(&mut command);
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(101)),
        Err(error) => error,
    };
    let _ = writeln!(
        std::io::stderr(),
        "error: could not run {}: {error}",
        Path::new(&program).display()
    );
    std::process::exit(101)
}

#[cfg(test)]
pub(crate) mod tests;

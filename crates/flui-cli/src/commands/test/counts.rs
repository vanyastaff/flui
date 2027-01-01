//! What instrumented test programs count, and the compiler's own LLVM that reads it.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::programs::{Program, Project};
use crate::build::toolchain::environment::rust_sysroot;
use crate::error::{CliError, CliResult, ResultExt};
use crate::interrupt::Stop;
use crate::process_tree::{End, follow};
use crate::runner::CargoCommand;
use crate::ui;

/// The variable an instrumented program takes the name of the file it writes its counts to from.
const COUNTS: &str = "LLVM_PROFILE_FILE";

/// The counts of one run's programs, which are gone with it.
#[derive(Debug)]
pub(super) struct Counts {
    /// Holds what is not kept.
    scratch: tempfile::TempDir,
    /// The directory the programs write to, and the names of the files there.
    written: PathBuf,
    names: String,
}

impl Counts {
    /// Kept in a directory of their own in `directory`, which is made.
    ///
    /// # Errors
    ///
    /// The directory that cannot be made, or whose path is not Unicode.
    pub(super) fn try_in(directory: &Path) -> CliResult<Self> {
        let scratch = std::fs::create_dir_all(directory)
            .and_then(|()| {
                tempfile::Builder::new()
                    .prefix("counts-")
                    .tempdir_in(directory)
            })
            .context("failed to create a directory")?;
        let written = scratch.path().join("counts");
        std::fs::create_dir(&written).context("failed to create a directory")?;
        // Several processes of one program share a file, which each adds its counts to as it ends:
        // `%m` is the program, and one of eight files is taken by the process's number.
        let names = written.join("%8m.profraw");
        let names = names.to_str().map(str::to_owned).ok_or_else(|| {
            let name = directory.display();
            CliError::command_failed(format!("the path {name} is not Unicode"), None)
        })?;
        Ok(Self {
            scratch,
            written,
            names,
        })
    }

    /// The directory that is gone with the counts.
    pub(super) fn scratch(&self) -> &Path {
        self.scratch.path()
    }

    /// Has the tests of `program` write down what they count.
    pub(super) fn take_from(&self, program: &mut Program) {
        program.set_variable(COUNTS, &self.names);
    }

    /// What all of them counted together, in a file `llvm_profdata` writes; `None` where none did.
    ///
    /// # Errors
    ///
    /// What the tool answered, and [`CliError::Interrupted`] once `stop` says so.
    pub(super) fn merged(&self, llvm_profdata: &Path, stop: &Stop) -> CliResult<Option<PathBuf>> {
        let mut counts = std::fs::read_dir(&self.written).context("failed to read the counts")?;
        if counts.next().is_none() {
            return Ok(None);
        }
        let merged = self.scratch().join("merged.profdata");
        let mut merge = Command::new(llvm_profdata);
        // One program that was stopped as it wrote leaves a file that holds nothing.
        merge
            .args(["merge", "--sparse", "--failure-mode=all", "--output"])
            .arg(&merged)
            .arg(&self.written);
        run(merge, stop)?;
        Ok(Some(merged))
    }
}

/// `cargo`, whose instrumented programs write no counts but those told to ([`Counts::take_from`]).
pub(super) fn counts_nothing(cargo: CargoCommand) -> CargoCommand {
    cargo.env(COUNTS, if cfg!(windows) { "NUL" } else { "/dev/null" })
}

/// The program `name` of the LLVM of the project's compiler, which alone is sure to read what it
/// counts, or the one `variable` names.
///
/// # Errors
///
/// [`CliError::ToolNotFound`] when the toolchain has it not.
pub(super) fn llvm_tool(project: &Project, variable: &str, name: &str) -> CliResult<PathBuf> {
    if let Some(named) = std::env::var_os(variable) {
        return Ok(PathBuf::from(named));
    }
    let sysroot = rust_sysroot(project.directory())?;
    let beside = sysroot.join("lib/rustlib").join(project.host()).join("bin");
    let tool = beside.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if tool.is_file() {
        return Ok(tool);
    }
    Err(CliError::ToolNotFound {
        tool: name.to_owned(),
        suggestion: format!(
            "`rustup component add llvm-tools` in the project adds the one of its toolchain, and \
             `{variable}` names another"
        ),
    })
}

/// The tool that puts the counts of several programs together.
///
/// # Errors
///
/// Those of [`llvm_tool`].
pub(super) fn llvm_profdata(project: &Project) -> CliResult<PathBuf> {
    llvm_tool(project, "LLVM_PROFDATA", "llvm-profdata")
}

/// What `tool` printed, which runs until `stop`.
pub(super) fn run(tool: Command, stop: &Stop) -> CliResult<String> {
    ui::debug(format!("running: {tool:?}"));
    let name = tool.get_program().to_string_lossy().into_owned();
    let mut printed = Vec::new();
    let end = follow(tool, None, stop, |chunk| printed.extend_from_slice(chunk))
        .with_context(|| format!("failed to start {name}"))?;
    let printed = String::from_utf8_lossy(&printed);
    match end {
        End::Ended(status) if status.success() => Ok(printed.into_owned()),
        End::Ended(status) => {
            let said = printed.trim();
            let failure = format!("{name} did not read what the tests counted: {said}");
            Err(CliError::command_failed(failure, status.code()))
        }
        End::Interrupted | End::OverTime => Err(CliError::Interrupted),
    }
}

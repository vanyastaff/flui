//! `flui drive explore`: a run nobody wrote (ADR-0238 §10). The application of the project is built once and
//! started afresh as often as the search and the shortening of what it finds take, so it goes to no app that
//! runs already.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::value_parser;
use flui_driver::explore::{Exploration, FoundDefect, Mix, Progress};
use flui_driver::trace::CodegenOptions;
use flui_driver::{Driver, Explore, Launch, Locator, TextScale};
use serde::Deserialize as _;
use serde_json::json;

use super::notation;
use super::trace::{printable, test_name, write_new};
use crate::build::platform::BuildUnit;
use crate::commands::mcp;
use crate::commands::run::BuildOf;
use crate::commands::run::built_app::{BuiltApp, Heap};
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::{interrupt, ui};

/// What is explored, and how.
#[derive(Debug, clap::Args)]
pub(super) struct Exploring {
    /// Explore this example of the package in place of its binary
    #[arg(long, value_name = "NAME", conflicts_with = "package")]
    example: Option<String>,
    /// Explore the binary of this package of the workspace
    #[arg(short, long, value_name = "NAME")]
    package: Option<String>,
    /// Choose from this seed: an app that does the same for the same input is explored the same way
    #[arg(long, value_name = "N", default_value_t = 0)]
    seed: u64,
    /// Take at most this many steps
    #[arg(long, value_name = "N", default_value_t = 300)]
    steps: u32,
    /// Take no step once this time went by, such as `90s` or `10m`. A failure found by then is still
    /// shortened, and the ways to the defects are, for 30 seconds at most
    #[arg(long = "for", value_name = "TIME", value_parser = mcp::time)]
    lasting: Option<Duration>,
    /// Go on until this many different failures are found
    #[arg(long, value_name = "N", default_value_t = 1, value_parser = value_parser!(u32).range(1..=100))]
    failures: u32,
    /// Press keys alone, as a person who uses no pointer does
    #[arg(long)]
    keyboard: bool,
    /// Leave alone what this locator describes and all within it, such as `name="Sign out"`; may be
    /// given more than once
    #[arg(long, value_name = "LOCATOR", value_parser = described)]
    avoid: Vec<Locator>,
    /// Write the failure as a Rust test to this new file, such as `tests/basket.rs`; the ones after it
    /// go to `tests/basket_2.rs` and on
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// How the test starts the app, as a Rust expression, such as `Launch::headless(|| App)` (default:
    /// as it was explored)
    #[arg(long, value_name = "EXPR", requires = "output")]
    launch: Option<String>,
    /// What the app is started with
    #[arg(last = true, value_name = "ARGS")]
    args: Vec<String>,
}

impl Exploring {
    fn mix(&self) -> Mix {
        if self.keyboard {
            Mix::KEYBOARD
        } else {
            Mix::default()
        }
    }
}

/// A locator that says of one element whether it is meant.
fn described(text: &str) -> Result<Locator, String> {
    let locator =
        Locator::deserialize(notation::locator(text)?).map_err(|error| error.to_string())?;
    if locator.asks_of_one_element() {
        Ok(locator)
    } else {
        Err(
            "what is left alone is told by its own role, name, value, description, identifier and \
             state, not by where it stands"
                .to_owned(),
        )
    }
}

/// Explores the application of the project in the working directory, and says what went wrong in it.
///
/// # Errors
///
/// [`CliError::Refused`] when something did, and when the app does not start;
/// [`CliError::Usage`] for `session`, since an exploration starts the app itself, for a file that is there already
/// or names no test, and for a unit the project has not; [`CliError::BuildFailed`]; [`CliError::Interrupted`]
/// once what was found by then is told.
pub(super) fn execute(asked: Exploring, session: Option<&Path>) -> CliResult<()> {
    if session.is_some() {
        return Err(CliError::Usage(
            "an exploration starts the app itself, time and again, and goes through no session: leave \
             out `--session`"
                .to_owned(),
        ));
    }
    let tests = asked
        .output
        .as_deref()
        .map(|first| Tests::written_to(first, asked.failures))
        .transpose()?;
    let unit = match (&asked.example, &asked.package) {
        (Some(example), _) => BuildUnit::Example(example.clone()),
        (None, Some(package)) => BuildUnit::Package(package.clone()),
        (None, None) => BuildUnit::DefaultBinary,
    };
    let app = BuiltApp::build(
        &unit,
        ui::policy().verbosity == ui::Verbosity::Verbose,
        Heap::AsItIs,
        &BuildOf::Run,
    )?;
    let names_a_binary = asked.launch.is_none() && !matches!(unit, BuildUnit::Example(_));
    if let Some(tests) = &tests
        && !tests.is_run(names_a_binary.then(|| app.directory()))
    {
        let why = if names_a_binary {
            format!(
                "it names the binary of `{}`, which cargo tells the tests of that package alone",
                app.package()
            )
        } else {
            "cargo runs what is in the `tests` of a package".to_owned()
        };
        let there = app.directory().join("tests");
        ui::warning(format!("keep the test in {}: {why}", there.display()))?;
    }
    let explored = explore(&asked, &app)?;
    let printed = print(&explored);
    if let Some(tests) = tests {
        let launch = asked
            .launch
            .unwrap_or_else(|| started_by(&unit, app.name(), app.package(), &asked.args));
        tests.write(&explored.found, &launch)?;
    }
    printed?;
    if interrupt::is_ending() {
        return Err(CliError::Interrupted);
    }
    match explored.found.len() {
        0 => Ok(()),
        1 => Err(CliError::Refused("the exploration found a failure".into())),
        many => Err(CliError::Refused(format!(
            "the exploration found {many} failures"
        ))),
    }
}

fn explore(asked: &Exploring, app: &BuiltApp) -> CliResult<Exploration> {
    let spinner = ui::spinner();
    spinner.start("Exploring");
    let stop = interrupt::for_calls();
    let launch = || {
        let fresh = app.launch().quiet().interruptible(stop);
        Driver::launch(asked.args.iter().fold(fresh, Launch::arg))
    };
    let mut explore = Explore::new(launch)
        .seed(asked.seed)
        .mix(asked.mix())
        .steps(asked.steps)
        .failures(usize::try_from(asked.failures).unwrap_or(usize::MAX))
        .interruptible(stop)
        .audits([])
        .at_larger_text(TextScale::DOUBLE)
        .watch(|progress| spinner.say(told(progress)));
    if let Some(lasting) = asked.lasting {
        explore = explore.lasting(lasting);
    }
    if !asked.avoid.is_empty() {
        explore = explore.avoid(|node| asked.avoid.iter().any(|locator| locator.describes(node)));
    }
    match explore.run() {
        Ok(explored) if explored.is_clean() => {
            // Of a clean one alone the word of a person who did not wait for its end.
            spinner.stop(if explored.cut_short.is_some() {
                "Ended early: nothing went wrong by then"
            } else {
                "Nothing went wrong"
            });
            Ok(explored)
        }
        Ok(explored) => {
            spinner.error("Something went wrong");
            Ok(explored)
        }
        Err(error) => {
            spinner.error("The app cannot be explored");
            Err(CliError::Refused(printable(&error)))
        }
    }
}

/// `progress` as the line a person waits by.
fn told(progress: &Progress) -> String {
    match (progress.shortening, progress.ways) {
        (Some(steps), _) => format!("Shortening a failure: {steps} steps are left of it"),
        (None, Some(defects)) => format!("Shortening the ways to {defects} defects"),
        (None, None) => format!(
            "Exploring: {} steps, {} screens, {} places of the code",
            progress.steps, progress.screens, progress.places
        ),
    }
}

/// Prints `explored` on standard output: a `drive.exploration` event with `--json`, else text.
fn print(explored: &Exploration) -> CliResult<()> {
    if ui::is_json() {
        ui::emit("drive.exploration", explored);
        return Ok(());
    }
    // It names elements by what the app shows.
    let mut text = String::new();
    for line in explored.to_string().lines() {
        text.push_str(&printable(&line));
        text.push('\n');
    }
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => Ok(written?),
    }
}

/// How a test of `package` starts what was explored: its `target`, which `unit` names.
fn started_by(unit: &BuildUnit, target: &str, package: &str, args: &[String]) -> String {
    let launch = match unit {
        BuildUnit::Example(_) => format!("Launch::cargo_example({target:?}).package({package:?})"),
        _ => format!("Launch::executable(env!(\"CARGO_BIN_EXE_{target}\"))"),
    };
    args.iter()
        .fold(launch, |launch, arg| format!("{launch}.arg({arg:?})"))
}

/// The files the failures go to, a test in each, none of them there yet.
#[derive(Debug, PartialEq, Eq)]
struct Tests(Vec<(PathBuf, String)>);

impl Tests {
    /// `first`, and beside it as many more as there may be failures, in a directory that is made for them.
    ///
    /// # Errors
    ///
    /// One of them is there already, names no test or cannot be written, which is said before the hours an
    /// exploration may take.
    fn written_to(first: &Path, failures: u32) -> CliResult<Self> {
        let named = |nth: u32| {
            let file = if nth == 1 {
                first.to_owned()
            } else {
                let stem = first.file_stem().unwrap_or_default().to_string_lossy();
                first.with_file_name(format!("{stem}_{nth}.rs"))
            };
            let name = test_name(&file).ok_or_else(|| {
                CliError::Usage(format!(
                    "no test is named after {}: begin the file's name with a letter, and take no word of Rust's",
                    file.display()
                ))
            })?;
            check_writable(&file)?;
            Ok((file, name))
        };
        (1..=failures)
            .map(named)
            .collect::<CliResult<_>>()
            .map(Self)
    }

    /// Whether cargo runs them: as tests of the package in `package`, or of any where none is given.
    fn is_run(&self, package: Option<&Path>) -> bool {
        // They are all in one directory.
        let found = self.0.first().and_then(|(file, _)| tested_package(file));
        found.is_some_and(|found| {
            package.is_none_or(|package| package.canonicalize().is_ok_and(|asked| asked == found))
        })
    }

    /// Writes each of `found_defects` to its file. One that cannot be written keeps none of the
    /// others back.
    ///
    /// # Errors
    ///
    /// The first of what kept one back.
    fn write(self, found_defects: &[FoundDefect], launch: &str) -> CliResult<()> {
        let mut kept_back = Ok(());
        for ((file, name), found) in self.0.into_iter().zip(found_defects) {
            kept_back = kept_back.and(written(&file, &name, found, launch));
        }
        kept_back
    }
}

/// Finds out that `file` can be written, by writing it. Nothing of that is left, nor a directory made for it.
fn check_writable(file: &Path) -> CliResult<()> {
    let made: Vec<&Path> = file
        .ancestors()
        .skip(1)
        .take_while(|directory| !directory.as_os_str().is_empty() && !directory.exists())
        .collect();
    let written = write_new(file, "").and_then(|()| {
        fs::remove_file(file).with_context(|| format!("could not take {} back", file.display()))
    });
    for directory in made {
        // One that was not made, or that something is in by now, stays as it is.
        let _ = fs::remove_dir(directory);
    }
    written
}

/// The directory of the package that cargo runs `file` as a test of: the nearest one, where `file` is in its
/// `tests`. Neither need be there yet, only the package.
fn tested_package(file: &Path) -> Option<PathBuf> {
    let manifest = |directory: &Path| {
        let text = fs::read_to_string(directory.join("Cargo.toml")).ok()?;
        text.parse::<toml::Table>().ok()
    };
    let file = std::path::absolute(file).ok()?;
    let (nearest, manifest) = file
        .ancestors()
        .skip(1)
        .find_map(|directory| Some((directory, manifest(directory)?)))?;
    let is_run = manifest.contains_key("package") && file.parent()? == nearest.join("tests");
    is_run.then(|| nearest.canonicalize().ok()).flatten()
}

/// Writes the test `name` of `found_defect` to `file`, and says so.
fn written(file: &Path, name: &str, found_defect: &FoundDefect, launch: &str) -> CliResult<()> {
    let source = found_defect
        .to_test(&CodegenOptions::new(name, launch))
        .map_err(|error| CliError::Usage(printable(&error)))?;
    write_new(file, &source)?;
    ui::emit(
        "drive.test",
        &json!({ "name": name, "file": ui::path(file) }),
    );
    ui::success(format!(
        "Wrote `{name}` to {}. It needs `flui-driver` as a dev-dependency",
        file.display()
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--keyboard` presses keys and does nothing else.
    #[test]
    fn a_keyboard_is_all_it_uses_when_asked() {
        #[derive(clap::Parser)]
        struct Alone {
            #[command(flatten)]
            asked: Exploring,
        }
        let mix = |args: &[&str]| {
            let args = ["explore"].iter().chain(args);
            <Alone as clap::Parser>::parse_from(args).asked.mix()
        };
        assert_eq!(mix(&["--keyboard"]), Mix::KEYBOARD);
        assert_eq!(mix(&[]), Mix::default());
    }

    /// A test that cargo would not run where it is kept, or not tell where the binary is, is told from one in
    /// the `tests` of the package.
    #[test]
    fn a_test_outside_its_package_is_told() {
        let workspace = tempfile::tempdir().expect("a directory");
        let manifest = |directory: &str, text: &str| {
            let directory = workspace.path().join(directory);
            fs::create_dir_all(&directory).expect("a directory");
            fs::write(directory.join("Cargo.toml"), text).expect("a manifest");
        };
        manifest("", "[workspace]\n");
        manifest("shop", "[package]\nname = \"shop\"\n");
        manifest("shop/till", "[package]\nname = \"till\"\n");
        let shop = workspace.path().join("shop");
        let rows = [
            // Of `shop`, of any package.
            ("shop/tests/basket.rs", true, true),
            ("shop/till/tests/basket.rs", false, true),
            // The workspace is no package.
            ("tests/basket.rs", false, false),
            ("shop/basket.rs", false, false),
            ("shop/tests/parts/basket.rs", false, false),
        ];
        for (file, of_shop, of_any) in rows {
            let path = workspace.path().join(file);
            let tests = Tests::written_to(&path, 2).expect("it can be written");
            assert_eq!(tests.is_run(Some(&shop)), of_shop, "{file}");
            assert_eq!(tests.is_run(None), of_any, "{file}");
        }
        let left = shop.join("tests").exists();
        assert!(!left, "a directory was left of tests that nobody wrote");
    }

    /// The test of a failure starts what was explored: an example of one package among several, and what
    /// it was started with.
    #[test]
    fn a_test_starts_what_was_explored() {
        let args = |args: &[&str]| args.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            started_by(&BuildUnit::DefaultBinary, "shop", "shop-app", &[]),
            "Launch::executable(env!(\"CARGO_BIN_EXE_shop\"))"
        );
        assert_eq!(
            started_by(
                &BuildUnit::Example("till".into()),
                "till",
                "shop-app",
                &args(&["--open", "a \"b\""])
            ),
            "Launch::cargo_example(\"till\").package(\"shop-app\").arg(\"--open\").arg(\"a \\\"b\\\"\")"
        );
    }
}

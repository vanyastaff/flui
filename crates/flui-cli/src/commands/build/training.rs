//! `flui build --pgo`: the application is built twice. The first build is of its tests and counts which
//! way FLUI and the application go while they run; the second is the application itself, optimized for
//! that way (`ARCHITECTURE.md`, "A build learns from the tests").

use std::path::Path;

use crate::build::error::BuildResult;
use crate::build::guide::Guide;
use crate::build::rustflags::release_rustflags;
use crate::build::toolchain::cargo;
use crate::build::{DesktopBuilder, platform::BuilderContext};
use crate::commands::test::{Lesson, train};
use crate::compiler_stand_in::{Role, StandIn};
use crate::error::{CliError, CliResult, ResultExt};
use crate::{interrupt, ui};

/// Where the two builds are, in the directory cargo builds the project into: `flui build --release`
/// after them finds its own as it left it.
const DIRECTORY: &str = "flui-pgo";

/// Runs the tests of the package `ctx` builds for `triple`, for what they teach.
///
/// # Errors
///
/// [`CliError::Unsupported`] when this machine does not run what is built for `triple`, and those of
/// [`train`].
pub(super) fn guide(ctx: &BuilderContext, triple: &str) -> CliResult<Guide> {
    let root = &ctx.workspace_root;
    let host = DesktopBuilder::detect_host_target(root)?;
    if host != triple {
        return Err(CliError::Unsupported {
            what: format!("--pgo for {triple} on {host}"),
            reason: "the compiler learns from the application's tests, which run on this machine: \
                     build on one of the target"
                .to_owned(),
        });
    }
    ui::emit("build.phase", &serde_json::json!({ "name": "train" }));
    ui::info("Running the tests, for the compiler to learn from them how the app is used")?;
    let selected = super::block_on(cargo::select_target(root, &ctx.target))?;
    let directory = cargo::target_directory(root)?.join(DIRECTORY);
    let stand_in = StandIn::try_new(Role::NamingCrates, root, &directory)
        .context("failed to have the compiler name the crates")?;
    let built_into = directory.join("tests");
    let lesson = lesson(ctx, triple, &selected, &built_into, &stand_in)?;
    let profile =
        train(&lesson).context("--pgo has the compiler learn from the application's tests")?;
    // What is left has no loop that asks whether the user said to stop.
    interrupt::ends_a_writer();
    Ok(Guide::try_new(&profile, &directory, stand_in)?)
}

/// The tests of the package `selected` is of, to be built as the application is, and to count.
fn lesson<'a>(
    ctx: &'a BuilderContext,
    triple: &str,
    selected: &'a cargo::CargoTarget,
    built_into: &'a Path,
    stand_in: &'a StandIn,
) -> BuildResult<Lesson<'a>> {
    let rustflags = release_rustflags(&ctx.workspace_root, triple, &Guide::counting_flags())?;
    let mut arguments = vec!["--target".to_owned(), triple.to_owned()];
    // The features too: a build that ships compiles FLUI without its debug events, and a function
    // with one is not the function without it.
    arguments.extend(selected.required_feature_args());
    arguments.extend(ctx.mode_args(selected.framework()));
    arguments.extend(Guide::arguments_into(built_into));
    // What is counted stands in the code before the link, which only takes longer to optimize it.
    arguments.extend(["--config", "profile.release.lto=false"].map(str::to_owned));
    arguments.extend(rustflags.args);
    let mut variables = DesktopBuilder::cargo_env(ctx, triple);
    variables.extend(rustflags.env);
    Ok(Lesson {
        directory: &ctx.workspace_root,
        package: &selected.package_id().repr,
        built_into,
        arguments,
        variables,
        stand_in,
    })
}

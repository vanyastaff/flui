//! Command-line interface for FLUI.
//!
//! This crate provides the `flui` CLI tool for creating, building, and managing
//! FLUI projects across multiple platforms (Windows, Linux, macOS, Android, iOS, Web).
//!
//! # Architecture
//!
//! The CLI is organized into several modules:
//! - [`commands`] - Individual command implementations
//! - [`config`] - Configuration file handling (flui.toml)
//! - [`error`] - Error types and result aliases
//! - [`templates`] - Project template generation
//! - [`types`] - Type-safe wrappers (newtypes) for validated values
//!
//! # Examples
//!
//! Create a new project:
//! ```bash
//! flui create my-app --template counter
//! ```
//!
//! Build for Android:
//! ```bash
//! flui build android --release
//! ```

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use std::fmt::{self, Display, Formatter};
use std::path::PathBuf;

/// Custom styles for CLI help output.
///
/// Uses cyan for headers and literals to match the `ui` module's palette.
const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
    .usage(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
    .literal(AnsiColor::Green.on_default())
    .placeholder(AnsiColor::Green.on_default())
    .error(AnsiColor::Red.on_default().effects(Effects::BOLD))
    .valid(AnsiColor::Green.on_default().effects(Effects::BOLD))
    .invalid(AnsiColor::Yellow.on_default().effects(Effects::BOLD));

mod agent;
mod app_id;
mod app_store;
mod build;
mod commands;
mod compiler_stand_in;
mod config;
mod declarations;
mod dep_info;
mod dependency_skills;
mod error;
#[cfg(test)]
mod hold;
mod https;
mod interrupt;
mod keys;
mod languages;
mod launch_color;
mod orientation;
mod output_lines;
mod proc;
mod process_tree;
mod project_names;
mod runner;
mod serve;
mod skills;
mod templates;
#[cfg(test)]
mod testing;
mod ui;
mod watch;

/// Command-line interface for FLUI - A declarative UI framework for Rust.
#[derive(Debug, Parser)]
#[command(name = "flui")]
#[command(about = "FLUI CLI - Build beautiful cross-platform apps with Rust", long_about = None)]
#[command(version)]
#[command(styles = STYLES)]
#[command(after_help = "\
Exit codes:
  0 success   1 failed or refused   2 usage   3 environment
  4 build/test failed
  5 device not found   6 not a FLUI project   7 needs a terminal   130 Ctrl-C

Environment:
  CI, FLUI_NON_INTERACTIVE   never prompt (same as --non-interactive)
  NO_COLOR, CLICOLOR_FORCE   colour policy when --color=auto

flui sends no telemetry and never touches the network unless a command
explicitly downloads something (`flui upgrade`, `cargo` fetching crates,
`flui doctor --domains` fetching each associated domain's files).")]
pub(crate) struct Cli {
    /// Subcommand to execute
    #[command(subcommand)]
    command: Commands,

    /// Show diagnostics: the commands flui runs, the probes it makes, the
    /// decisions it takes (dimmed `debug:` lines on stderr)
    #[arg(short, long, global = true, conflicts_with = "quiet")]
    verbose: bool,

    /// Suppress progress narration; keep warnings, errors and tool output
    #[arg(short, long, global = true)]
    quiet: bool,

    /// Machine-readable output: one JSON object per line on stdout
    /// (`{"event": ...}`), nothing decorative anywhere
    #[arg(long, global = true)]
    json: bool,

    /// When to use colour
    #[arg(long, global = true, value_enum, default_value_t = ui::ColorChoice::Auto, value_name = "WHEN")]
    color: ui::ColorChoice,

    /// Never prompt or read hot-keys; fail with a hint instead
    /// (implied by CI=1, FLUI_NON_INTERACTIVE=1, or a non-terminal stdin)
    #[arg(long, global = true)]
    non_interactive: bool,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Create a new FLUI project
    Create {
        /// Project name (if not provided, interactive mode will be used)
        name: Option<String>,

        /// Organization name (reverse domain notation)
        #[arg(long, default_value = "com.example")]
        org: String,

        /// Project template
        #[arg(long, value_enum, default_value = "counter")]
        template: Template,

        /// Target platforms (comma-separated)
        #[arg(long, value_delimiter = ',')]
        platforms: Option<Vec<Platform>>,

        /// Custom output directory
        #[arg(long)]
        path: Option<PathBuf>,

        /// Use a FLUI checkout (bare --local uses the current directory)
        #[arg(long, num_args = 0..=1, default_missing_value = ".", require_equals = true, value_name = "PATH")]
        local: Option<PathBuf>,

        /// Create a library instead of an application
        #[arg(long)]
        lib: bool,

        /// Interactive mode (prompt for all options)
        #[arg(short, long)]
        interactive: bool,

        /// Skip the `cargo check` that normally runs after scaffolding.
        ///
        /// The check only reports; it never fails the command. Skipping it
        /// makes `create` finish in well under a second — for scripted use,
        /// offline machines, or when you will build the project right away
        /// anyway.
        #[arg(long)]
        no_check: bool,

        /// Print the files that would be written and exit without writing
        /// anything (no directory, no git init, no cargo check).
        #[arg(long)]
        dry_run: bool,
    },

    /// Run the FLUI application with hot reload
    ///
    /// While the app runs, these keys work when stdin is a terminal:
    /// `r` rebuild and reload, `R` full restart, `c` clear the screen,
    /// `h` help, `q` (or Ctrl-C) quit and stop the app.
    ///
    /// `--device browser:<name>` (a browser from `flui devices`) builds the
    /// project for wasm32, serves the result on localhost, opens the
    /// browser, and reloads the page after every rebuild.
    Run {
        /// Target device: a name or UDID from `flui devices`
        /// (default: this desktop)
        #[arg(short, long)]
        device: Option<String>,

        /// Build in release mode
        #[arg(short, long)]
        release: bool,

        /// Disable hot reload: build and run once, then exit with the app
        #[arg(long, conflicts_with = "hot_reload")]
        no_hot_reload: bool,

        /// Enable hot reload (the default; kept for scripts)
        #[arg(long, hide = true)]
        hot_reload: bool,

        /// Scene-only hot-reload mode (Android): rebuild and push scene plugin
        /// without restarting the app. Much faster than full rebuild. The
        /// device is `--device`, or the one Android device `adb` sees online.
        #[arg(long, requires = "scene_crate")]
        scene: bool,

        /// Scene plugin crate name (used with --scene)
        #[arg(long, requires = "scene")]
        scene_crate: Option<String>,

        /// The application the plugin is copied into, an application
        /// identifier like `com.example.app` (used with --scene; default:
        /// flui.toml's `[app] id`)
        #[arg(long, requires = "scene")]
        package: Option<String>,

        /// Android target ABI (used with --scene)
        #[arg(long, default_value = "arm64-v8a")]
        target: String,

        /// Build profile (dev, release, bench)
        #[arg(long)]
        profile: Option<String>,

        /// Dev-server port for `--device browser:…` (0 picks a free one)
        #[arg(long, value_name = "PORT", default_value_t = 0)]
        web_port: u16,

        /// With `--device browser:…`: print the URL, do not open the browser
        #[arg(long)]
        no_open: bool,

        /// Serve the app to an AI agent (this desktop, an Android device, an iOS
        /// Simulator or a browser): starts it with a local endpoint and a launch token (a
        /// release build with the `driver` feature), then `flui mcp` connects
        /// to it. In a browser, this command starts the browser and carries
        /// the endpoint to the page
        #[arg(long, conflicts_with = "scene")]
        agent: bool,

        /// Started by `flui mcp` for a model: ends once its input closes, and starts
        /// nothing where another `flui run --agent` serves the project
        #[arg(long, requires = "agent", hide = true)]
        for_model: bool,

        /// Do not show rebuilds over the running app's windows. A debug run
        /// on this desktop otherwise shows that a rebuild runs and where it
        /// failed, through the app's local agent
        #[arg(long)]
        no_build_overlay: bool,

        /// With `--device browser:… --agent`: start the browser without a window
        #[arg(long, requires = "agent")]
        headless: bool,

        /// Register the application's URL schemes and file types with Windows
        /// from this development build, as a release build does by itself; an
        /// uninstaller removes them with
        /// `<app>.exe --flui-unregister-associations`
        #[arg(long)]
        register_associations: bool,

        /// Print in the terminal what of the app's code runs, a line for each: the
        /// handler a click or a key reached, the signals it wrote, the views built
        /// again. On this desktop, in a build with debug assertions or one with
        /// `--agent`; it adds `flui.trail=debug` to RUST_LOG. A `flui::mark!` prints
        /// without it, unless RUST_LOG hides `flui.mark`
        #[arg(long, conflicts_with = "scene")]
        trail: bool,

        /// Build with FLUI's `heap-count` global allocator so `flui inspect`,
        /// `perf.read`, and `perf.explain` record live Rust heap bytes (ADR-0603 §3)
        #[arg(long, conflicts_with = "scene")]
        heap: bool,
    },

    /// Serve a running app to an AI agent over MCP (stdio)
    ///
    /// Start the app with `flui run --agent`, or let the model start it with
    /// `--caps control --allow launch`; the MCP client launches
    /// `flui mcp` in the same project. The tools are the methods of the agent
    /// protocol, `window_snapshot` for `window.snapshot`: with no flag those
    /// that read a window and its log, find and act on elements, wait and
    /// take a screenshot, and with `--caps control` the reload, the animation
    /// clock and the app's process too. stdout carries the protocol only.
    Mcp(commands::mcp::McpArgs),

    /// Call a running app once, from the command line
    ///
    /// Each method of the development protocol is a command: `flui drive window
    /// snapshot` prints the app's accessibility tree, `flui drive element tap
    /// --name Save` presses a button, `flui drive wait until --appears
    /// name=Saved` waits for what follows. Start the app with
    /// `flui run --agent`. Exits 1 when the app refuses the call or a check
    /// it answers does not hold.
    ///
    /// `flui drive references` asks no app: it lists, shows, takes and refuses what the tests of the
    /// project in the working directory would change in its references, the files they hold a result to.
    Drive(commands::drive::DriveArgs),

    /// Look into a running app in a window of its own
    ///
    /// Shows the app's widget, render, layer and semantics trees beside its
    /// picture: click the picture to select what is there, select a node to
    /// read its properties and where its widget was made, and go to another
    /// tree to see the node that belongs to it there. It only reads, so a
    /// person or an agent goes on using the app, and an app that is started
    /// again is looked into again. Start the app with `flui run --agent`. The
    /// first call builds the inspector from the FLUI sources the project
    /// depends on.
    Inspect(commands::inspect::InspectArgs),

    /// Record a running app's input to a file
    ///
    /// Writes what the app's UI runtime applies (its input, gesture
    /// decisions and preference revisions) as an input recording, the JSON
    /// Lines that `flui-testing` replays. Start the app with
    /// `flui run --agent`. Ctrl-C stops the recording; closing the window
    /// ends it too. It records beside a `flui mcp` that drives the app.
    Record {
        /// Where the recording goes; `-` writes it to stdout
        #[arg(value_name = "FILE")]
        output: std::path::PathBuf,
        /// The window whose runtime is recorded, as `flui drive window list`
        /// names it (`w3@7f2m`); may be left out when the app has one window
        #[arg(long, value_name = "WINDOW")]
        window: Option<String>,
        /// Keep the text rows carry (typed text, input-method strings,
        /// window titles); it is redacted otherwise
        #[arg(long)]
        keep_text: bool,
        /// Record what the platform backend was handed too: each stream it
        /// journals goes to DIR/<n>.jsonl as a native recording, and
        /// DIR/index.json names them
        #[arg(long, value_name = "DIR")]
        native: Option<std::path::PathBuf>,
        /// Session file written by `flui run --agent` (default: the nearest
        /// `target/flui-agent.json`, or FLUI_AGENT_ENDPOINT and FLUI_AGENT_TOKEN)
        #[arg(long, value_name = "FILE")]
        session: Option<std::path::PathBuf>,
    },

    /// Build the FLUI application
    Build {
        /// Target platform
        platform: BuildTarget,

        /// Build in release mode (optimized)
        #[arg(short, long)]
        release: bool,

        /// Desktops: run the application's tests and have the compiler optimize the
        /// application for the way they went (profile-guided optimization). Takes
        /// about twice as long as `--release` alone
        #[arg(long, requires = "release", conflicts_with_all = ["universal", "dry_run"])]
        pgo: bool,

        /// Output directory
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// iOS: Build a static library/XCFramework rather than an application
        #[arg(long = "lib", conflicts_with = "example")]
        library: bool,

        /// iOS: Build for this exact available simulator UDID
        #[arg(long, conflicts_with = "universal")]
        simulator: Option<String>,

        /// iOS: Build device + simulator libraries (XCFramework without an Xcode project);
        /// macOS: fuse the arm64 and x86_64 binaries with `lipo`
        #[arg(long)]
        universal: bool,

        // `--example` and `--package`, shared with `flui doctor`.
        #[command(flatten)]
        unit: commands::build::UnitSelection,

        /// iOS and macOS: print how the bundle would be signed (its entitlements,
        /// the commands for the bundle as staged and where its nested code is
        /// looked for) and compile nothing
        #[arg(long)]
        dry_run: bool,

        /// macOS: have Apple notarise the signed .app, so that a downloaded copy
        /// opens, with the API key [app_store] in flui.toml names
        #[arg(long)]
        notarize: bool,

        /// Windows: package the application as MSIX, its identity from flui.toml
        #[arg(long)]
        msix: bool,

        /// iOS: also make the archive (.ipa) App Store Connect and TestFlight take
        #[arg(long)]
        ipa: bool,

        /// Linux: also make an AppImage, one executable file, with `appimagetool`
        #[arg(long)]
        appimage: bool,

        /// Linux: also make a Flatpak bundle, with `flatpak`
        #[arg(long)]
        flatpak: bool,

        /// Android: also make an app bundle (.aab), the form Google Play takes,
        /// signed with the APK's key
        #[arg(long)]
        aab: bool,

        /// Android: build for this ABI (repeat for several) [default: arm64-v8a]
        #[arg(long = "abi", value_name = "ABI", value_parser = build::android::ABIS)]
        abis: Vec<String>,
    },

    /// Run tests
    Test {
        /// Test filter
        filter: Option<String>,

        /// Run only the tests inside the library and the binaries
        #[arg(long, conflicts_with = "integration")]
        unit: bool,

        /// Run only the tests in `tests/`
        #[arg(long)]
        integration: bool,

        /// Build in release mode
        #[arg(short, long)]
        release: bool,

        /// Run only the tests that failed when they last ran
        #[arg(long)]
        failed: bool,

        /// How many tests run at once; else `--test-threads` after `--`, then `RUST_TEST_THREADS`,
        /// then the number of hardware threads. One where `--nocapture` shows their output
        #[arg(short, long, value_name = "N")]
        jobs: Option<std::num::NonZeroUsize>,

        /// Stop a test that runs longer, and fail it. A documentation example and a program with
        /// `harness = false` have no limit
        #[arg(long, value_name = "SECONDS", default_value_t = commands::test::DEFAULT_TIMEOUT_SECS)]
        timeout: std::num::NonZeroU64,

        /// Run a test that failed again, up to N times; one that then passes is reported
        #[arg(long, value_name = "N", default_value_t = 0)]
        retries: u32,

        /// Start no test after the first failure
        #[arg(long)]
        fail_fast: bool,

        /// Run one part of the tests, so several machines run all of them: 1/3 is the first of
        /// three
        #[arg(long, value_name = "PART/PARTS")]
        shard: Option<commands::test::Shard>,

        /// Write the frame capture of every step a scenario tester takes, not only of a failed
        /// one, under the commit's capture root. Needs a filter: a capture of a large tree costs
        /// tens of milliseconds
        #[arg(long, requires = "filter")]
        capture: bool,

        /// Fail a golden this machine cannot verify, instead of going on: for a machine that has the
        /// adapter `goldens.toml` names, such as CI's
        #[arg(long)]
        goldens: bool,

        /// Write each reference that differs or is missing, as its test draws it: the picture of a golden,
        /// the layout of a screen, the baseline of a capture
        #[arg(long, conflicts_with_all = ["goldens", "watch"])]
        bless: bool,

        /// Run no test: show each reference that a run found to differ, with its numbers and
        /// files, and ask whether to accept or refuse it. Under CI or without a terminal, list them
        /// and exit 1 while any waits. What of the store cannot be read is told, and exits 1 too
        #[arg(long, conflicts_with_all = [
            "filter", "unit", "integration", "release", "failed", "jobs", "timeout", "retries",
            "fail_fast", "shard", "capture", "goldens", "bless", "watch", "junit", "coverage",
            "harness_args",
        ])]
        review: bool,

        /// With `--review`: write what waits to this file as one HTML page, with the pictures before and
        /// after. The page asks nothing and loads nothing; the review goes on after it
        #[arg(long, value_name = "FILE", requires = "review")]
        page: Option<std::path::PathBuf>,

        /// Go on after the run: each save runs the tests it reaches, and a save of a source ends the
        /// run it overtakes
        #[arg(short, long, conflicts_with_all = ["failed", "shard", "junit"])]
        watch: bool,

        /// Write the run to this file as JUnit's XML, which CI services read
        #[arg(long, value_name = "FILE")]
        junit: Option<std::path::PathBuf>,

        /// Tell which lines of the app the tests did not run, and write how often each ran to this
        /// file in the format of `lcov`, else to `flui-coverage/lcov.info` in cargo's directory.
        /// Needs the toolchain's `llvm-tools`
        #[arg(
            long,
            value_name = "FILE",
            num_args = 0..=1,
            default_missing_value = "",
            require_equals = true,
            conflicts_with = "watch"
        )]
        coverage: Option<commands::test::CoverageReport>,

        /// Arguments for the test harness (after `--`), such as `--exact`, `--skip NAME`,
        /// `--ignored` or `--nocapture`; one it does not know goes to each test's process
        #[arg(last = true)]
        harness_args: Vec<String>,
    },

    /// Analyze project for issues
    ///
    /// Checks the project's agent skills (`.agents/skills`, `.claude/skills`,
    /// `skills`) against the Agent Skills format, then runs clippy.
    Analyze {
        /// Automatically fix issues
        #[arg(long, conflicts_with = "skills")]
        fix: bool,

        /// Enable pedantic lints
        #[arg(long, conflicts_with = "skills")]
        pedantic: bool,

        /// Check only the agent skills (`SKILL.md`) at these paths: a skill directory, a
        /// `SKILL.md`, or a directory of skills
        #[arg(long, value_name = "PATH", num_args = 1..)]
        skills: Option<Vec<std::path::PathBuf>>,
    },

    /// Copy the agent skills the app's FLUI dependencies ship
    ///
    /// A FLUI package ships its skills under `skills/` beside its manifest.
    /// `flui skills sync` copies each one the app resolves into
    /// `.agents/skills`, where the app's agent reads them, and removes the
    /// copies of packages the app no longer depends on. `flui analyze`
    /// reports a copy that is out of date.
    Skills {
        #[command(subcommand)]
        subcommand: SkillsSubcommand,
    },

    /// Check FLUI environment setup
    ///
    /// Exits 3 when a required component is missing. Optional toolchains
    /// (Android, iOS, Web) only warn unless selected explicitly.
    Doctor {
        /// Show paths and versions for every check
        #[arg(short, long)]
        verbose: bool,

        /// Check only Android toolchain
        #[arg(long)]
        android: bool,

        /// Check only iOS toolchain
        #[arg(long)]
        ios: bool,

        /// Check only Web toolchain
        #[arg(long)]
        web: bool,

        /// Install what can be installed automatically (missing `rustup`
        /// targets) and re-check
        #[arg(long)]
        fix: bool,

        /// Check a manifest FLUI does not write (an embedding project's
        /// AndroidManifest.xml, PrivacyInfo.xcprivacy or Info.plist) against what the
        /// crates of the project in the current directory declare; repeatable
        #[arg(long = "manifest", value_name = "PATH")]
        manifests: Vec<std::path::PathBuf>,

        /// Fetch each associated domain's apple-app-site-association and
        /// assetlinks.json (the only network this command touches) and check
        /// that they open the application
        #[arg(long)]
        domains: bool,

        // `--example` and `--package` select the member whose domains
        // `--domains` checks, as `flui build` selects it.
        #[command(flatten)]
        unit: commands::build::UnitSelection,
    },

    /// List available devices
    Devices {
        /// Show detailed device information
        #[arg(long)]
        details: bool,

        /// Filter by platform
        #[arg(long, value_enum)]
        platform: Option<DevicePlatform>,
    },

    /// Manage emulators and simulators
    Emulators {
        #[command(subcommand)]
        subcommand: EmulatorSubcommand,
    },

    /// Find what is wrong with the app and where it is slow, in one run
    ///
    /// Builds the app, starts it and explores it by itself: taps, typing,
    /// scrolling. Prints a score from 0 to 100 and under it the failures with
    /// the steps that reach them, the steps whose frames ran late with what
    /// took the time, the defects of each screen, and the ways there and
    /// back that leave memory behind each time. Exits 1 when it found a
    /// failure.
    Check {
        /// Check this example of the package in place of its binary
        #[arg(long, value_name = "NAME", conflicts_with = "package")]
        example: Option<String>,
        /// Check the binary of this package of the workspace
        #[arg(short, long, value_name = "NAME")]
        package: Option<String>,
        /// Choose the steps from this seed
        #[arg(long, value_name = "N", default_value_t = 0)]
        seed: u64,
        /// Take at most this many steps
        #[arg(long, value_name = "N", default_value_t = 200)]
        steps: u32,
        /// Take no step once this time went by, such as `30s` or `2m`; the ways
        /// there and back are then repeated for as long again at most, and a failure
        /// found is shortened for as long again
        #[arg(long = "for", value_name = "TIME", default_value = "45s", value_parser = commands::mcp::time)]
        lasting: std::time::Duration,
        /// Fail when the score, from 0 to 100, is under this
        #[arg(long, value_name = "SCORE", value_parser = clap::value_parser!(u8).range(0..=100))]
        min_score: Option<u8>,
        /// Compare with the report an earlier check kept in this file, and fail
        /// for a failure, a kind of defect or a way that leaves memory behind that
        /// one had not, in place of every failure
        #[arg(long, value_name = "FILE")]
        against: Option<PathBuf>,
        /// Keep the report in this file, for a later `--against`
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
        /// What the app is started with
        #[arg(last = true, value_name = "ARGS")]
        args: Vec<String>,
    },

    /// Frame performance across runs
    Perf {
        #[command(subcommand)]
        subcommand: PerfSubcommand,
    },

    /// Upload a built application to its store
    ///
    /// `flui upload ios` hands the `.ipa` of `flui build ios --release --ipa`
    /// to App Store Connect, from any host, with the API key `[app_store]` in
    /// `flui.toml` names, and waits for App Store Connect to read it.
    Upload {
        /// The store's platform
        #[arg(value_enum)]
        target: UploadTarget,

        /// The archive (default: the one the last build left)
        #[arg(value_name = "FILE")]
        archive: Option<PathBuf>,

        /// Return once the archive is sent, before App Store Connect has read it
        #[arg(long)]
        no_wait: bool,
    },

    /// Clean build artifacts
    Clean {
        /// Deep clean (including cargo caches)
        #[arg(long)]
        deep: bool,

        /// Clean one platform only: android, ios, web or desktop (every
        /// desktop target shares one output directory)
        #[arg(long)]
        platform: Option<String>,
    },

    /// Update the `flui` CLI and project dependencies
    Upgrade {
        /// Update the CLI only (`cargo install flui-cli`)
        #[arg(long = "self", conflicts_with = "dependencies")]
        self_update: bool,

        /// Update project dependencies only (`cargo update`)
        #[arg(long)]
        dependencies: bool,

        /// Report what would change without installing anything
        #[arg(long)]
        check: bool,
    },

    /// Manage platform support for your project
    Platform {
        #[command(subcommand)]
        subcommand: PlatformSubcommand,
    },

    /// Format source code
    Format {
        /// Check formatting without modifying files
        #[arg(long)]
        check: bool,
    },

    /// Link a capability crate: enable its facade feature (or `cargo add`
    /// it), then show how to register its plugin and what it declares
    Add {
        /// The facade feature (e.g. `system`) or, without one, the crate name
        capability: String,
    },

    /// Generate shell completions
    Completions {
        /// Shell type (bash, zsh, fish, powershell, elvish)
        #[arg(value_enum)]
        shell: Option<Shell>,
    },
}

#[derive(Debug, Subcommand)]
enum PlatformSubcommand {
    /// Add platform support
    Add {
        /// Platform to add
        platforms: Vec<String>,
    },

    /// Remove platform support
    Remove {
        /// Platform to remove
        platform: String,

        /// Do not ask for confirmation (required in CI / with --json)
        #[arg(short = 'y', long)]
        yes: bool,
    },

    /// List supported platforms
    List,
}

#[derive(Debug, Subcommand)]
enum SkillsSubcommand {
    /// Copy the skills of the app's FLUI dependencies into `.agents/skills`
    /// and remove the copies of packages it no longer depends on
    Sync,
}

#[derive(Debug, Subcommand)]
enum PerfSubcommand {
    /// Measure a running app's frame times until Enter or the end of input
    ///
    /// Starts a `perf.start` span on the window as an observer, beside a
    /// `flui mcp` that drives the app, and stops it when standard input gives
    /// a line or ends. The span's report is appended to FILE as one line of
    /// JSON, the records `flui perf trend` reads. Start the app with
    /// `flui run --agent`.
    Record {
        /// The records file the line is appended to
        #[arg(value_name = "FILE")]
        output: std::path::PathBuf,
        /// The scenario measured, named as its perf baseline file is
        #[arg(long)]
        scenario: String,
        /// The window measured, as `flui drive window list` names it (`w3@7f2m`);
        /// may be left out when the app has one window
        #[arg(long, value_name = "WINDOW")]
        window: Option<String>,
        /// The run's number, which orders the history (a workflow's
        /// `GITHUB_RUN_NUMBER`)
        #[arg(long, default_value_t = 0)]
        run: u64,
        /// Where the app runs; a trend compares a platform with itself
        #[arg(long, default_value = std::env::consts::OS)]
        platform: String,
        /// The commit the app was built from
        #[arg(long, default_value = "")]
        commit: String,
        /// Session file written by `flui run --agent` (default: the nearest
        /// `target/flui-agent.json`, or FLUI_AGENT_ENDPOINT and FLUI_AGENT_TOKEN)
        #[arg(long, value_name = "FILE")]
        session: Option<std::path::PathBuf>,
    },

    /// Name the views that build while you use a running app, and what asks for it
    ///
    /// Counts from now until Enter or the end of input, as an observer, beside a
    /// `flui mcp` or a person who drives the app. Prints one line per view type and
    /// place of creation, the longest to build first: how often it built, how often its
    /// parent handed it an equal one, the time its own builds took, what asked for them,
    /// and the field that keeps it from being skipped when its parent builds. A release
    /// build of the app names no places and no fields. Start the app with
    /// `flui run --agent`.
    Views {
        /// The most views named, 64 at most
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=64))]
        top: u32,
        /// The window measured, as `flui drive window list` names it (`w3@7f2m`);
        /// may be left out when the app has one window
        #[arg(long, value_name = "WINDOW")]
        window: Option<String>,
        /// Session file written by `flui run --agent` (default: the nearest
        /// `target/flui-agent.json`, or FLUI_AGENT_ENDPOINT and FLUI_AGENT_TOKEN)
        #[arg(long, value_name = "FILE")]
        session: Option<std::path::PathBuf>,
    },

    /// Judge tonight's frame times against earlier runs
    ///
    /// Each record is one scenario's `perf.stop` report on one run, a line
    /// of JSON. A scenario whose 90th-percentile frame time is over the 95th
    /// percentile of its last 30 earlier runs on the same platform gets a
    /// warning; the command never fails on a frame time (ADR-0396 §4).
    Trend {
        /// Tonight's records, JSON Lines
        #[arg(value_name = "FILE")]
        tonight: std::path::PathBuf,
        /// Directory of earlier runs' records files (`*.jsonl`, searched
        /// two levels deep); a missing directory is an empty history
        #[arg(long, value_name = "DIR")]
        history: std::path::PathBuf,
        /// Append the Markdown table to this file too
        /// (`$GITHUB_STEP_SUMMARY` in a workflow)
        #[arg(long, value_name = "FILE")]
        summary: Option<std::path::PathBuf>,
        /// Print each warning as a GitHub workflow command too
        #[arg(long)]
        github: bool,
    },
}

#[derive(Debug, Subcommand)]
enum EmulatorSubcommand {
    /// List available emulators and simulators
    List {
        /// Filter by platform (android or ios)
        #[arg(long)]
        platform: Option<String>,
    },

    /// Launch a specific emulator or simulator
    Launch {
        /// Emulator name to launch
        name: String,
    },
}

/// Available project templates.
///
/// Every variant listed here generates a distinct, compile-tested project;
/// the CLI never silently substitutes another template.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq, Hash, Default)]
pub(crate) enum Template {
    /// Counter app: a stateful widget, a button, and a widget test (default)
    #[default]
    Counter,
    /// "Hello, FLUI!" stateless app
    Basic,
    /// The smallest runnable app: one `main` that shows one `Text`
    Empty,
    /// Reusable widget library (`--lib`): a component plus a widget test
    Widget,
}

impl Display for Template {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Basic => write!(f, "basic"),
            Self::Counter => write!(f, "counter"),
            Self::Widget => write!(f, "widget"),
            Self::Empty => write!(f, "empty"),
        }
    }
}

impl Template {
    /// Get a human-readable description of the template.
    #[must_use]
    pub(crate) const fn description(&self) -> &'static str {
        match self {
            Self::Basic => "Hello, FLUI! stateless app",
            Self::Counter => "Counter app with a stateful widget and a widget test",
            Self::Widget => "Reusable widget library with a widget test",
            Self::Empty => "Smallest runnable app",
        }
    }

    /// Whether this template produces a library crate rather than a binary.
    #[must_use]
    pub(crate) const fn is_library(&self) -> bool {
        matches!(self, Self::Widget)
    }
}

/// Platform filter for `flui devices`.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DevicePlatform {
    /// This machine
    Desktop,
    /// Android devices and emulators (via `adb`)
    Android,
    /// iOS simulators (macOS only)
    Ios,
    /// Installed web browsers
    Web,
}

/// Target platforms for FLUI applications.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Platform {
    /// Microsoft Windows
    Windows,
    /// Linux distributions
    Linux,
    /// Apple macOS
    Macos,
    /// Google Android
    Android,
    /// Apple iOS
    Ios,
    /// Web browser (WASM)
    Web,
}

impl Display for Platform {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows => write!(f, "windows"),
            Self::Linux => write!(f, "linux"),
            Self::Macos => write!(f, "macos"),
            Self::Android => write!(f, "android"),
            Self::Ios => write!(f, "ios"),
            Self::Web => write!(f, "web"),
        }
    }
}

/// The stores `flui upload` hands an application to, by platform.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq)]
enum UploadTarget {
    /// App Store Connect: the App Store and TestFlight
    Ios,
}

/// Build targets for the FLUI application.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq, Hash)]
pub(crate) enum BuildTarget {
    /// Google Android
    Android,
    /// Apple iOS
    Ios,
    /// Web browser (WASM)
    Web,
    /// Microsoft Windows
    Windows,
    /// Linux distributions
    Linux,
    /// Apple macOS
    Macos,
    /// Build for the current host platform
    Desktop,
}

impl Display for BuildTarget {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Android => write!(f, "android"),
            Self::Ios => write!(f, "ios"),
            Self::Web => write!(f, "web"),
            Self::Windows => write!(f, "windows"),
            Self::Linux => write!(f, "linux"),
            Self::Macos => write!(f, "macos"),
            Self::Desktop => write!(f, "desktop"),
        }
    }
}

impl BuildTarget {
    /// Get the Rust target triple for this build target.
    ///
    /// `macos` resolves to the *host* architecture's darwin triple: a build is
    /// normally for the machine running it, and returning a fixed
    /// `x86_64-apple-darwin` silently produced an Intel binary on Apple
    /// Silicon. `--universal` (handled by the builder, not here) widens it to
    /// both architectures.
    #[must_use]
    pub(crate) const fn target_triple(&self) -> &'static str {
        match self {
            Self::Windows => "x86_64-pc-windows-msvc",
            Self::Linux => "x86_64-unknown-linux-gnu",
            Self::Macos => Self::host_darwin_triple(),
            Self::Android => "aarch64-linux-android",
            Self::Ios => "aarch64-apple-ios",
            Self::Web => "wasm32-unknown-unknown",
            Self::Desktop => {
                #[cfg(target_os = "windows")]
                {
                    "x86_64-pc-windows-msvc"
                }
                #[cfg(target_os = "linux")]
                {
                    "x86_64-unknown-linux-gnu"
                }
                #[cfg(target_os = "macos")]
                {
                    Self::host_darwin_triple()
                }
                #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
                {
                    "unknown"
                }
            }
        }
    }

    /// The darwin triple matching the machine the CLI itself was built for.
    #[must_use]
    pub(crate) const fn host_darwin_triple() -> &'static str {
        #[cfg(target_arch = "aarch64")]
        {
            "aarch64-apple-darwin"
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            "x86_64-apple-darwin"
        }
    }
}

fn main() {
    // Before anything is spawned: no child (or daemon it starts) may keep
    // this process's stdout/stderr open behind the caller's back.
    proc::keep_own_stdio_private();

    // An image build names this program cargo's rustc wrapper (ADR-0394 §1).
    if let Some(record) = std::env::var_os(commands::run::image_compile::RECORD_VARIABLE) {
        commands::run::image_compile::wrap(std::path::Path::new(&record));
    }

    // `flui test --coverage` and `flui build --pgo` name this program the compiler.
    compiler_stand_in::stand_in_for_the_compiler();

    // `flui test` names this program the runner of the test programs cargo starts.
    if let Some(starts) = std::env::var_os(commands::test::COLLECT_VARIABLE) {
        commands::test::collect(std::path::Path::new(&starts));
    }

    let cli = Cli::parse();

    let verbosity = if cli.verbose {
        ui::Verbosity::Verbose
    } else if cli.quiet {
        ui::Verbosity::Quiet
    } else {
        ui::Verbosity::Normal
    };
    let mode = if cli.json {
        ui::OutputMode::Json
    } else {
        ui::OutputMode::Human
    };
    ui::install(mode, verbosity, cli.color, cli.non_interactive);
    let verbose = cli.verbose;

    // Dispatch command
    let result: crate::error::CliResult<()> = match cli.command {
        Commands::Create {
            name,
            org,
            template,
            platforms,
            path,
            local,
            lib,
            interactive,
            no_check,
            dry_run,
        } => {
            let template = if lib { Template::Widget } else { template };
            let options = commands::create::CreateOptions {
                local,
                skip_check: no_check,
                dry_run,
            };
            if interactive || name.is_none() {
                // Interactive mode — newtypes already validated by prompts
                (|| {
                    if !ui::is_interactive() {
                        return Err(crate::error::CliError::NonInteractive {
                            what: "flui create without a project name".into(),
                            hint: "pass the name: flui create <NAME> [--org ORG] [--template T]"
                                .into(),
                        });
                    }
                    let config = commands::create_interactive::interactive_create()?;
                    commands::create::execute(
                        config.name,
                        config.org,
                        config.template,
                        config.platforms.or(platforms),
                        path,
                        options,
                    )
                })()
            } else {
                // Non-interactive mode — validate raw strings into newtypes
                (|| {
                    let Some(name) = name else {
                        unreachable!("name is Some due to previous check")
                    };
                    let project_name = crate::project_names::ProjectName::for_new_project(name)?;
                    let org_id = crate::project_names::OrganizationId::new(org)?;
                    commands::create::execute(
                        project_name,
                        org_id,
                        template,
                        platforms,
                        path,
                        options,
                    )
                })()
            }
        }

        Commands::Run {
            device,
            release,
            no_hot_reload,
            hot_reload: _,
            scene,
            scene_crate,
            package,
            target,
            profile,
            web_port,
            no_open,
            headless,
            agent,
            for_model,
            no_build_overlay,
            register_associations,
            trail,
            heap,
        } => {
            if scene {
                let scene_crate = scene_crate
                    .expect("BUG: clap `requires` guarantees --scene-crate with --scene");
                commands::run::execute_scene(
                    &scene_crate,
                    package.as_deref(),
                    device.as_deref(),
                    &target,
                    release,
                )
            } else {
                commands::run::execute(
                    device,
                    release,
                    !no_hot_reload,
                    profile,
                    verbose,
                    commands::run::RunOptions {
                        web: commands::run::WebOptions {
                            port: web_port,
                            open: !no_open,
                            headless,
                        },
                        agent,
                        for_model,
                        build_overlay: !no_build_overlay,
                        heap,
                        asks: commands::run::AppAsks {
                            register_associations,
                            trail,
                        },
                    },
                )
            }
        }

        Commands::Mcp(args) => commands::mcp::execute(args),

        Commands::Drive(args) => commands::drive::execute(args),

        Commands::Inspect(args) => commands::inspect::execute(&args),

        Commands::Record {
            output,
            window,
            keep_text,
            native,
            session,
        } => commands::record::execute(commands::record::RecordArgs {
            output,
            window,
            keep_text,
            native,
            session,
        }),

        Commands::Build {
            platform,
            release,
            pgo,
            output,
            universal,
            unit,
            library,
            simulator,
            dry_run,
            notarize,
            msix,
            ipa,
            appimage,
            flatpak,
            aab,
            abis,
        } => commands::build::execute(
            platform,
            commands::build::BuildOptions {
                release,
                pgo,
                universal,
                library,
                simulator,
                unit,
                dry_run,
                notarize,
                msix,
                ipa,
                appimage,
                flatpak,
                aab,
                abis,
            },
            output,
        ),

        Commands::Test {
            filter,
            unit,
            integration,
            release,
            capture,
            goldens,
            bless,
            review,
            page,
            harness_args,
            failed,
            jobs,
            timeout,
            retries,
            fail_fast,
            shard,
            watch,
            junit,
            coverage,
        } => commands::test::execute(&commands::test::TestOptions {
            review,
            page,
            watch,
            junit,
            coverage,
            failed,
            jobs,
            timeout_secs: timeout,
            retries,
            fail_fast,
            shard,
            filter,
            unit,
            integration,
            release,
            capture,
            goldens: match (bless, goldens) {
                (true, _) => commands::test::GoldenPolicy::Blessed,
                (_, true) => commands::test::GoldenPolicy::Required,
                _ => commands::test::GoldenPolicy::Verified,
            },
            harness_args,
        }),

        Commands::Analyze {
            fix,
            pedantic,
            skills,
        } => commands::analyze::execute(match skills {
            Some(dirs) => commands::analyze::Scope::Skills(dirs),
            None => commands::analyze::Scope::Project { fix, pedantic },
        }),

        Commands::Skills { subcommand } => match subcommand {
            SkillsSubcommand::Sync => commands::skills::sync(),
        },

        Commands::Doctor {
            verbose: doctor_verbose,
            android,
            ios,
            web,
            fix,
            manifests,
            domains,
            unit,
        } => commands::doctor::execute(commands::doctor::DoctorOptions {
            verbose: doctor_verbose || verbose,
            android,
            ios,
            web,
            fix,
            manifests,
            domains,
            unit,
        }),

        Commands::Devices { details, platform } => commands::devices::execute(details, platform),

        Commands::Emulators { subcommand } => match subcommand {
            EmulatorSubcommand::List { platform } => {
                commands::emulators::execute_list(platform.as_deref())
            }
            EmulatorSubcommand::Launch { name } => commands::emulators::execute_launch(&name),
        },

        Commands::Check {
            example,
            package,
            seed,
            steps,
            lasting,
            min_score,
            against,
            save,
            args,
        } => commands::check::execute(&commands::check::CheckArgs {
            example,
            package,
            seed,
            steps,
            lasting,
            min_score,
            against,
            save,
            args,
        }),
        Commands::Perf { subcommand } => match subcommand {
            PerfSubcommand::Record {
                output,
                scenario,
                window,
                run,
                platform,
                commit,
                session,
            } => commands::perf::execute_record(commands::perf::RecordArgs {
                output,
                scenario,
                target: commands::perf::SpanTarget { window, session },
                run,
                platform,
                commit,
            }),
            PerfSubcommand::Views {
                top,
                window,
                session,
            } => commands::perf::execute_views(commands::perf::ViewsArgs {
                target: commands::perf::SpanTarget { window, session },
                top,
            }),
            PerfSubcommand::Trend {
                tonight,
                history,
                summary,
                github,
            } => commands::perf::execute_trend(commands::perf::TrendArgs {
                tonight,
                history,
                summary,
                github,
            }),
        },

        Commands::Upload {
            target: UploadTarget::Ios,
            archive,
            no_wait,
        } => commands::upload::execute(archive, no_wait),

        Commands::Clean { deep, platform } => commands::clean::execute(deep, platform),

        Commands::Upgrade {
            self_update,
            dependencies,
            check,
        } => commands::upgrade::execute(self_update, dependencies, check),

        Commands::Platform { subcommand } => match subcommand {
            PlatformSubcommand::Add { platforms } => commands::platform::add(&platforms),
            PlatformSubcommand::Remove { platform, yes } => {
                commands::platform::remove(&platform, yes)
            }
            PlatformSubcommand::List => commands::platform::list(),
        },

        Commands::Format { check } => commands::format::execute(check),

        Commands::Completions { shell } => commands::completions::execute(shell),

        Commands::Add { capability } => commands::add::execute(&capability),
    };

    if let Err(e) = result {
        let code = e.exit_code();
        match e {
            // A deliberate cancel is not a failure: no red text, exit 0.
            crate::error::CliError::UserCancelled => {
                let _ = ui::outro_cancel("Cancelled");
            }
            crate::error::CliError::Interrupted => {
                let _ = ui::outro_cancel("Interrupted");
                ui::emit(
                    "error",
                    &serde_json::json!({ "message": "interrupted", "code": code }),
                );
            }
            e => {
                let message = format_error_chain(&e);
                let _ = ui::error(&message);
                ui::emit(
                    "error",
                    &serde_json::json!({ "message": message, "code": code }),
                );
            }
        }
        std::process::exit(code);
    }
}

/// Keep command context and its actionable underlying cause visible together.
pub(crate) fn format_error_chain(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str("\nCaused by: ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

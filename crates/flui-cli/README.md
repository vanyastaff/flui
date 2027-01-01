# flui

[![crates.io](https://img.shields.io/crates/v/flui-cli.svg)](https://crates.io/crates/flui-cli)
[![CI](https://github.com/vanyastaff/flui/actions/workflows/ci.yml/badge.svg?branch=main&event=schedule)](https://github.com/vanyastaff/flui/actions/workflows/ci.yml)
[![MSRV](https://img.shields.io/badge/MSRV-1.101-blue.svg)](https://github.com/vanyastaff/flui/blob/main/crates/flui-cli/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](#license)

The command-line tool for the [FLUI](https://github.com/vanyastaff/flui)
framework. It scaffolds projects, runs them with hot reload, builds for every
platform, and checks your environment.

FLUI is at 0.x: the framework API and this tool's `flui.toml` keys can still
change between minor versions. The CLI contract that scripts depend on
(flags, `--json` events, exit codes) is listed below and changes are called
out in the [changelog](https://github.com/vanyastaff/flui/blob/main/CHANGELOG.md).

- **Fast to install and start.** A standalone binary that links no framework
  runtime (only the wire crates `flui-protocol` and `flui-driver`):
  `cargo install flui-cli` compiles no framework code, and the tool starts in
  about 25 ms.
- **Scriptable.** Every command has `--json` (NDJSON on stdout), a documented
  exit-code contract, and `--non-interactive`; human text never touches
  stdout.
- **Honest.** No telemetry, no network access unless a command asks for it,
  no placeholder features: everything listed here works and is tested.
- **Familiar.** The commands and hot-keys follow `flutter`; see
  [Coming from Flutter](#coming-from-flutter).

## Installation

```bash
cargo install flui-cli --locked
```

Prebuilt binaries for Linux (x86_64, aarch64), macOS (Intel, Apple
silicon) and Windows (x86_64) are attached to every
[GitHub release](https://github.com/vanyastaff/flui/releases), with a
`SHA256SUMS` file. From 0.1.1, [`cargo binstall`](https://github.com/cargo-bins/cargo-binstall)
installs the right one:

```bash
cargo binstall flui-cli
```

0.1.0's binstall metadata does not match its Linux and macOS archives, so on
those systems binstall falls back to building 0.1.0 from source; unpack the
archive by hand to use the prebuilt binary.

Both routes install two binaries: `flui`, and `cargo-flui` so that
`cargo flui <command>` is the same CLI with the same exit codes.

From a checkout (the CLI and the framework then share one source tree):

```bash
git clone https://github.com/vanyastaff/flui.git
cd flui
cargo install --path crates/flui-cli --locked
```

Requires Rust 1.101 or newer with Cargo, rustup and Git. Platform toolchains
are only needed for the platforms you build: Xcode command line tools for
macOS and iOS; for Android the SDK (`ANDROID_HOME`) with `platform-tools`,
`build-tools` and an NDK, `cargo-ndk`, the `aarch64-linux-android` target,
and a JDK (only the signing tools run on it; no Gradle unless you add a
`platforms/android/gradlew`); the `wasm32-unknown-unknown` target and `wasm-bindgen-cli` (the
version your project's `wasm-bindgen` crate resolves to; the build tells you
the exact `cargo install` otherwise) for the web. `flui doctor` tells you
what is missing and how to fix it.

## Quick start

```bash
flui doctor                      # is the machine ready?
flui create my_app               # counter template, git init, cargo check
cd my_app
flui run                         # build, launch, watch; r / R / q keys
flui build macos --release       # a signed-ready .app, path printed at the end
```

Until the framework itself is on crates.io, a generated project depends on
the FLUI git tag that matches the CLI's version (`flui = { git = "…", tag =
"v0.1.0" }`), which every release creates, or on `branch = "main"` when the
CLI was built from the repository between releases; the first `cargo build`
clones it. Inside the FLUI checkout, generate against the local source instead:
`flui create my_app --local --path ../apps`.

## Commands

| Command | What it does |
|---------|--------------|
| `flui create [NAME]` | Scaffold a project from a template. Prompts when `NAME` is omitted and a terminal is attached. |
| `flui run` | Build and run with hot reload; hot-keys while running. |
| `flui check` | Explore the app of the project for a short time and print one report: a score, the failures with the steps that reach them, the slow steps with what took the time, the screen defects, the ways there and back that leave memory behind. See [Checking an app in one run](#checking-an-app-in-one-run). |
| `flui mcp` | MCP server over stdio that lets an AI agent read and drive an app started with `flui run --agent`. See [Driving an app from an agent](#driving-an-app-from-an-agent). |
| `flui drive <group> <member>` | Make one call of an app started with `flui run --agent`: read its tree, tap, type, wait, audit, reload. `flui drive references` needs no app: it lists, shows, takes and refuses what the tests would change. See [From the command line](#from-the-command-line). |
| `flui inspect` | Open a window beside an app started with `flui run --agent` that shows its trees, its picture and the properties of what you click; with `--trace DIR`, the window of a trace that a session left, step by step; with `--profile FILE`, a time line that was saved. See [Looking into a running app](#looking-into-a-running-app). |
| `flui record <file>` | Write the input of an app started with `flui run --agent` to a recording file until Ctrl-C; `--native <dir>` writes its backend streams too. See [Driving an app from an agent](#driving-an-app-from-an-agent). |
| `flui perf record <file>` | Measure the frame times of an app started with `flui run --agent` until Enter or the end of input, and append them to a records file. See [Frame times across runs](#frame-times-across-runs). |
| `flui perf trend <file>` | Judge a records file against the records of earlier runs and warn for a scenario slower than its history. See [Frame times across runs](#frame-times-across-runs). |
| `flui perf views` | Name the views that build while you use an app started with `flui run --agent`, how often and why. See [What rebuilds, and why](#what-rebuilds-and-why). |
| `flui build <platform>` | Build for `desktop`, `macos`, `windows`, `linux`, `ios`, `android` or `web`; prints every artifact with its size. `--pgo` has a desktop build [learn from the tests](#a-build-that-learns-from-the-tests). `flui build android --aab` also makes the app bundle Google Play takes, `flui build windows --msix` an MSIX package, and `flui build linux` an AppImage with `--appimage` and a Flatpak bundle with `--flatpak`. |
| `flui upload ios` | Hands an `.ipa` to App Store Connect from any host and waits for its verdict. See [Uploading to App Store Connect](#uploading-to-app-store-connect). |
| `flui test` | Runs each test in a process of its own, those that failed last time first: one that hangs is stopped alone, one that aborts is named. `--watch` runs what each save reaches, `--coverage` tells the lines no test ran, `--bless` takes the golden pictures and layouts, `--review` shows each that differs and takes it alone, or writes them all as a page with `--page`, and `--goldens` requires them. `--failed`, `--timeout`, `--retries`, `--shard`, `--fail-fast`, `-j`, `--unit`, `--integration`, `--release`, `--junit`, and harness args after `--`. See [Testing](#testing). |
| `flui analyze` | Lints the workspace's agent skills (`SKILL.md` under `.agents/skills`, `.claude/skills` and `skills` at the workspace root; a link to a directory is not followed, and a link target must stay inside its skill), then `cargo clippy --workspace --all-targets -D warnings` (`--pedantic`, `--fix`). `--skills <PATH>…` lints only the skills under those paths, and fails on a path that holds none. |
| `flui skills sync` | Copies the agent skills the app's FLUI dependencies ship (`skills/<skill>/SKILL.md` beside a package's manifest; a FLUI package is one named `flui` or `flui-…`, or one depending on `flui` or `flui-sdk`) into `.agents/skills`, as `<package>-<skill>` where the skill is not named after its package, and removes the copies of packages the app no longer depends on. A copy holds a `.flui-dependency` file naming its package and version; a directory without one is the app's own and is never replaced. `flui analyze` fails on a copy that differs from what the app resolves now. |
| `flui format` | `cargo fmt --all` (`--check` exits 4 when unformatted). |
| `flui clean` | Cargo artifacts and every platform's build output; `--platform <android\|ios\|web\|desktop>` cleans one platform's output instead, and `--deep` adds what platform build tools write in `platforms/`. A directory given to `flui build --output` is yours to clean. |
| `flui add <capability>` | Link a capability crate (`flui add system`): enables its facade feature, prints the `.plugin(…)` line that registers it and what it declares for the manifests. |
| `flui doctor` | Environment and project checks with fix hints; `--fix` installs missing `rustup` targets, `--manifest` checks a manifest FLUI does not write, `--domains` fetches what each associated domain serves, of the member `--package` or `--example` names. |
| `flui devices` | Desktop, Android (`adb`), iOS simulators and browsers, with the ids `--device` takes. |
| `flui emulators list|launch` | List and start Android AVDs and iOS simulators. |
| `flui platform add|remove|list` | Manage the platforms declared in `flui.toml` (`remove --yes` for scripts). |
| `flui upgrade` | Update project dependencies; `--self` reinstalls the CLI; `--check` only reports. |
| `flui completions <shell>` | Completion script for bash, zsh, fish, PowerShell or elvish. |

Every command accepts the global flags:

| Flag | Effect |
|------|--------|
| `--json` | One JSON object per line on stdout; nothing decorative anywhere. |
| `-q`, `--quiet` | No progress narration; warnings, errors and tool output stay. |
| `-v`, `--verbose` | Diagnostics on stderr: the commands flui runs, the probes it makes, the paths it skips. |
| `--color auto|always|never` | `auto` honours `NO_COLOR`, `CLICOLOR_FORCE` and `TERM=dumb`. |
| `--non-interactive` | Never prompt or read keys; implied by `CI`, `FLUI_NON_INTERACTIVE`, or a non-terminal stdin. |

Human output always goes to stderr. Stdout carries only payloads you would
pipe: completion scripts and `--json` events.

## Creating projects

```bash
flui create my_app                          # counter (default)
flui create my_app --template basic         # Hello, FLUI! stateless app
flui create my_app --template empty         # smallest runnable app
flui create my_widgets --lib                # widget library with a widget test
flui create my_app --org com.example --platforms macos,ios,web
flui create my_app --dry-run                # list the files, write nothing
flui create my_app --no-check               # skip the post-scaffold cargo check
```

Every template listed by `--template` generates a distinct, compile-tested
project; there are no placeholders. Generated files are deterministic (no
timestamps, no random ids), and `flui` is the only framework dependency
(`use flui::prelude::*;`).

Every project carries a `rust-analyzer.toml` that sends rust-analyzer's
checks to `target/rust-analyzer`, in whatever editor runs it. The check an
editor starts on each save then never holds the lock on `target/` that
`flui run`'s rebuild of the same save needs.

Every project also carries what an AI coding agent reads: `AGENTS.md` (the
commands, the skills and the rules for the project; `CLAUDE.md` imports it),
the skills under `.agents/skills/` in the [Agent Skills](https://agentskills.io/specification)
format (`flui-views`, `flui-tests`, and for an application `flui-drive`), and
for an application a `.mcp.json` that registers `flui mcp`.

`--local` points the dependency at a FLUI checkout: bare `--local` means the
current directory, `--local=/path/to/flui` an explicit one. The `=` is
required so that `flui create --local my_app` still treats `my_app` as the
project name. `--path` chooses the parent directory of the new project.

Without a name and with a terminal attached, `flui create` runs a wizard. In
CI (or with `--non-interactive`) it exits 7 with the flags to pass instead of
hanging.

## Running

```bash
flui run                                    # debug, hot reload
flui run --release                          # optimized, no hot reload
flui run --no-hot-reload                    # build and run once
flui run --no-build-overlay                 # rebuilds reported in the terminal only
flui run --trail                            # print which handlers, signal writes and builds each input ran
flui run --device 90D572B1-...              # an iOS simulator UDID from `flui devices`
flui run --device browser:chrome            # wasm32 build, served on localhost, page reloads on rebuild
flui run --device browser:firefox --web-port 8080 --no-open   # fixed port, URL printed only
flui run --device emulator-5554             # Android: build the APK, install, start, follow logcat
flui run --profile bench
flui run --register-associations            # Windows: register the URL schemes and file types from a debug build
```

On Android the project's library is compiled as a `cdylib` with `cargo ndk`,
packaged into an APK by the SDK's own build-tools (no Gradle, no Java project: see
[Building](#building)), installed with `adb install -r`, and its
`FluiActivity` started; `adb logcat --pid` of the app is the session's
output. A change rebuilds, reinstalls and restarts; `q` or Ctrl-C
force-stop the app.

In a browser the project's `fn main` is compiled for `wasm32-unknown-unknown`
as it is (`run_app` picks the web runner there), `wasm-bindgen --target web`
produces `app.js` + `app_bg.wasm` under `pkg/<hash>/`, the build writes the page that loads them
and a dev server on `127.0.0.1` serves that directory. Every rebuild reloads
the open page; `r` rebuilds by hand, `q` stops the server.

While the app runs and stdin is a terminal:

| Key | Action |
|-----|--------|
| `r` | Rebuild and reload |
| `R` | Rebuild everything, then start the app again from that build |
| `c` | Clear the screen |
| `h` | Show the key legend |
| `q` or Ctrl-C | Stop the app and exit |

Hot reload works in two modes, chosen by the project (and by
`FLUI_RUN_IMAGES=0`, which runs the process restart in place of images):

- **Process restart**: `src/` and `Cargo.toml` are watched; on change, and on
  `R`, the app is rebuilt while it keeps running and replaced only by a build
  that succeeded. The run starts the executable the build wrote, from a copy
  staged under `target/<profile>/flui-run/` and named by its content, so the
  next build never writes the file the app runs (which Windows refuses). It
  sets the library path `cargo run` sets but not its other variables
  (`CARGO_*`, a `.cargo/config.toml` `[env]`) or a configured `runner`; the
  asset root comes from `FLUI_ASSET_ROOT`. A build of the content the app runs
  leaves it running, so a save and an `app_reload` of the same edit restart it
  once, and an edit that builds the same bytes (on Linux, one to a comment
  alone) does not restart it. The changes saved while a build runs are one
  rebuild.
- **Image** (a desktop application whose library holds its `#[flui::main]`
  function, as `flui create` writes it): the run builds a development dylib of
  the library's dependencies and a launcher once, then each edit of the library
  as an image the running process maps, and the element tree keeps each `State`
  whose layout the edit left alone (ADR-0394). An edit to a manifest, the lock
  file, the build script, a `.cargo` configuration or another crate replaces the
  process. Between two builds of the dylib, an edit of the library's sources runs
  its last compile again without cargo, which would check every unit of the
  graph first. A package with a build script, a project that names a rustc
  wrapper of its own, a crate below the package, a restart and a compile that
  cannot run build the image through cargo. Linux, macOS and Windows run it. A dylib
  that fails to build, or on Windows holds more than 55,000 exports, runs the
  process restart instead until the dependencies change, since no edit of the
  application fixes it.

A debug process restart, and an image session, show each rebuild
over the app's windows, as Vite's and Next.js's dev servers do over a page
(Flutter's tool writes it to the console only): a chip while the build runs, and
while the last build failed a panel of its errors with their `file:line:column`, until the next build. Nothing of it
is in the app's tree and it takes no input, so a test or `flui mcp` that
drives the app acts on the same app. `flui run --no-build-overlay` turns it
off; a release run and a profile other than `dev` never show it. The run
reports it as an observer of the app's agent, over a session of its own that
writes no session file
([ADR-0395](../../docs/adr/ADR-0395-a-rebuild-is-shown-over-the-app-it-will-replace.md)),
so `flui mcp` still finds and drives the run started with `--agent`.

Ctrl-C, and on Unix a `SIGTERM` to the CLI, always stop the app before the CLI
exits and report exit code 130; `q` stops it and exits 0, so supervisors can tell
the two apart. Hot-keys need a Unix terminal; elsewhere the loop still runs,
driven by file changes and Ctrl-C.

Android scene hot reload (rebuild and push a scene plugin without restarting
the app): `flui run --scene --scene-crate <crate>`. The plugin goes to the
device `--device` names, or the one Android device online, and into the
application `--package` names, or `flui.toml`'s `[app] id`.

## Driving an app from an agent

**Experimental.** The agent protocol is 0.x: its methods, tool arguments and
replies can change in any minor release.

```bash
flui run --agent                         # debug build, on this desktop
flui run --agent --release               # release build with the `driver` feature
flui run --agent --device emulator-5554  # debug build, on an Android device
flui run --agent --device browser:chrome --headless  # debug build, in a page
flui run --agent --device 90D572B1-...   # debug build, on an iOS Simulator
```

`flui run --agent` gives the app a private local endpoint (a Unix socket in a
`0700` directory, or a named pipe on Windows) and a random launch token, and
writes both to `target/flui-agent.json`. Every debug FLUI app serves its
driver agent there with no code of its own (ADR-0239); an optimized build
gets the `driver` feature of `flui` (or of `flui-app` for an app that names the
runtime crate), under the key the app names it by. On an Android device the
app binds an abstract socket (`@flui-agent-…`), which `am start` names in the
intent's extras with the token, and the session file names the loopback port
that `adb forward` carries to it; the forward is removed when the run ends. In
a browser the command starts the browser itself, in a profile of its own
(without a window under `--headless`), installs the page's launch object before
the app's module runs, and serves the session's local endpoint by carrying each
connection to the page: Firefox through WebDriver BiDi (one too old to report a
navigation's commit is refused with the version the link needs), Chrome,
Chromium, Edge, Brave and Opera through the DevTools protocol, neither needing a
driver of its own. A reload ends the page's connections and `flui mcp` connects
again. On an iOS Simulator, which shares the Mac's file system, the app binds
the desktop's socket: `simctl launch` hands it the endpoint and the token as
`SIMCTL_CHILD_` variables, and the command stays with the app, its output and its
exit, until either ends. That run builds the app once and does not rebuild it on
saves. The command refuses Safari, which has neither protocol without
`safaridriver`. With `--json` it emits `run.agent.ready {endpoint, session, run?}`,
with `forwarded` (the port's address) on Android and `relayed` (the endpoint
this command serves) in a browser; the token stays out of the stream.

The agent's client launches `flui mcp` in the same project; an application `flui create`
made registers it in `.mcp.json`:

```json
{ "mcpServers": { "flui": { "command": "flui", "args": ["mcp", "--caps", "control,layout"] } } }
```

`flui mcp` finds the session from the nearest `target/flui-agent.json`
(`CARGO_TARGET_DIR` is honoured), from `--session <file>`, or from
`FLUI_AGENT_ENDPOINT` and `FLUI_AGENT_TOKEN`. It connects on the first tool
call and again if the app restarted, so it can be registered before the app
runs. It serves MCP 2026-07-28 and the revisions back to 2024-11-05.

Each tool is a method of the agent protocol, named for it (`window_snapshot` is
`window.snapshot`), with the method's parameters as its schema. With no flag it
lists the core ones, and `--caps` adds groups:

| Group | Tools |
|-------|-------|
| core | `window_list`, `window_snapshot` (the accessibility tree), `window_screenshot` (an image), `window_log` (panics a view or a callback contained, dropped frames), `element_locate`, `element_tap`, `element_type_text`, `element_press_keys`, `element_scroll_into_view`, `element_perform_action`, `audit_screen` (what is wrong with the screen: content with no room, cut text, a control nobody can reach, name or read), `wait_until`, `session_close` (let the app go) |
| `control` | `app_launch` (builds and starts the app, where you allow it), `app_reload`, `app_process`, `app_memory` (what the app holds on its heap), `app_check` (a report with a score: failures, late frames, screen defects, memory that stays), `app_explore` (looks for what nobody tried, and audits each screen), `app_trail` (which of the application's code ran), `clock_set` (pause and step animations), `wait_settled`, `wait_frames`, `window_placement`, `window_environment` (the user's preferences and what the widgets make of them), `window_dialog`, `dialog_set_answerer` and `dialog_answer` (a dialog of the system, answered in its place), `emulation_set_preferences` (shows a window as for a user with larger text, a dark appearance, less motion or high contrast), `app_build`, `app_config` and the overlays |
| `input` | the other gestures (a drag, a swipe, a pinch, a long press), raw input, `element_actionability` and the input journal |
| `inspect` | the widget, render and layer trees |
| `pixels` | `window_rendered_screenshot`; `references_list` and `references_show`: what the last runs of the tests would change in the project's references (goldens, layouts, baselines of captures), each before, after and marked, with no app running; `references_accept` and `references_refuse`, where you allow them |
| `record` | `window_announcements` |
| `perf` | `perf_start` and `perf_stop`; `perf_explain`: where the time of the frames went since a `perf_start` with `timeline: true`, how many ran past their budget, the views and render objects that took the most with their lines, the heaviest steps of the raster and the GPU, the slowest frames, and what makes the numbers untrustworthy; `perf_read`, the same time line whole: what each build, layout and paint of a frame took, in order |
| `audit` | `audit_text_scale` (what of a window's layout breaks as its text grows, each defect once with the smallest scale that shows it, or with none where a smaller one was not judged whole) |
| `layout` | `layout_explain`: how far a label is off the centre of its button, or one element from another, the gaps to its neighbours, and which padding, alignment or spacing did it, with its line; `window_layout_shifts`: what an edit moved, against the screen from before the last reload |

A tool that reaches past the app is listed only where you allow it: with `--caps control --allow files`
`dialog_answer_path` answers an open file dialog with paths of the machine the app runs on, any of
them, for the app to read or write. Without it a model answers a dialog with files it writes in the call.

With `--caps control --allow launch` a model needs no app that runs: `app_launch` starts `flui run --agent`
in the directory the server was started in, on the device it names (`desktop`, or one `flui devices`
lists), and answers once the app runs, with the windows it shows. A build that fails answers with the
compiler's errors and leaves nothing running, so the model mends the source and launches again; an app
that ends as it starts answers with its last lines. The model names no program and no arguments, and
starts nothing while a `flui run --agent` of yours serves the project. The app it started ends with
`session_close` and with the server. The project's build scripts and the app run with your rights, as
under `flui run`.

With `--caps pixels` a model sees what `flui test --review` would ask you of: `references_list` names each
reference a run would change, and `references_show` has the part of a picture that differs, before,
after and marked in one image, or the lines of a text. No app has to run. Taking one stays yours, unless you
add `--allow references`: then `references_accept` and `references_refuse` are listed, for changes the model
names one by one and only when you ask for it. They name no path, write only what a test of this project left
for its own files, and do nothing where `CI` is set.

`--tools` and `--exclude-tools` choose tools by name, and `--read-only` leaves out
all that change the app. Reads go over an observer's connection, so the driver's
seat is taken by the first call that acts; a connection with no call for
`--idle-timeout` (5 minutes) that left nothing in the app is closed, and the seat
is free again. A model that is done frees it at once with `session_close`: the app runs on, unless
`app_launch` started it, and the next call connects again. `flui mcp --help` lists the flags.

Calls are made in the order they came, each once the one before it was answered, so a read finds
what the act before it did. `wait_until`, `wait_settled` and `wait_frames` hold up none of the calls
after them, which may bring about what they wait for: a state it leaves is always seen, an event that
comes once can be missed by a hair. A client that gives a call a `progressToken`
is told every two seconds that the call goes on.

`--traces <dir>` keeps what the model does as a trace, `mcp-1.flui-trace` in that
directory for the first connection to the app, `mcp-2.flui-trace` for the one after a
restart, and [`flui drive trace codegen`](#from-the-command-line) writes it as a Rust
test, also while the model goes on. The model reads where its trace is in the first answer over
each connection, and the server prints it on stderr once the connection is closed. Every call
goes over one connection, which takes the driver's seat at the first call and stays open, and one
at a time, a wait too.
`--keep-text` and `--keep-captures` keep in a trace what they keep in a drive session's.
The trace ends whole when the client leaves or the server is told to end: a call still under way then
is withdrawn from the app.

An answer that holds elements is text, a line for each
(`- button "Save" [ref=e12@7f2m] [actions=invoke]`), of at most `max_tokens` (8000 when
left out): a larger tree loses its deepest elements, and each place says how many
and under which handle to read them. Any other answer is JSON, as structured
content its schema describes. A pixel of a screenshot is a point of the window,
scaled down where a model would not read the image whole
([ADR-0486](../../docs/adr/ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md)).

An act answers with what it changed in the tree. The first answer over a connection
that replaced a broken one says so. A restarted app numbers its elements from the start, so each
handle carries four characters of the run it is of, `e12@7f2m`, and is passed back whole. One of
another run is refused `stale`, one without them `invalid_argument`, and nothing is sent
([ADR-0502](../../docs/adr/ADR-0502-a-handle-a-front-end-shows-carries-a-mark-of-its-run.md)).
A failure is the protocol's error object (`code`, `message`, `retry`,
`effect`). `window` may be left out when the app has one, but not beside a point, `since` or `root`,
which are places in one run of the app. A call the client cancels is withdrawn:
a press the app had not begun is never made. The token keeps out other
users and remote callers, not other processes of the same user.

`app_reload` rebuilds the app and applies the build (`at_least`: `reassemble`,
`restart`, `process_restart`). It answers the outcome (`applied` with the tier,
`unchanged` when the app already runs the build, or `failed` with the compiler's
errors), `elapsed_ms`, `reason`, what the reload built (`edited` with the first
`file` saved, relative to the run, or `requested`), and `fallback` when the run
replaced the process because the app did not apply the build (`no_outcome`,
`unapplied`, `restart_failed`, `agent_gone`, `unrecognized_outcome`). The
`flui run --agent` that started the app answers it, not
the app: a run that rebuilds on each save serves it at a run endpoint of its
own, private as the app's and admitting the same token, and names it `run` in
the session file (ADR-0401) before `run.agent.ready`. A run that does not rebuild on saves
(`--no-hot-reload`, `--release`, an iOS Simulator) names none, and
`app_reload` answers `not_supported` there. No mechanism restarts the app in its
process yet, so `restart` is applied as `process_restart`.

`app_process` is answered there too, so it still answers after the app has
crashed and its own endpoint is gone. It reads the process the run started
last: whether it runs, its exit `code` or the `signal` that ended it, and the
last 100 lines of its standard error (`stderr`, each cut at 1 KiB, a line over
64 KiB counting as one line per piece, with
`dropped` counting the older lines). The exit is reported once the app's output
is read to its end, or 2 s after the exit when a process the app left behind
holds the pipe open. An app the run stops itself, to restart it or as the run
ends, reads as ended by that stop: signal 9 on Unix, code 1 on Windows. A run
that serves no run endpoint (`--no-hot-reload`,
`--release`) has no `app_process` either; a run that starts the app on a device
or in a page answers `not_supported`, and before the first build has started
the app it answers `not_found`. To keep the tail, a desktop `--agent` run that
rebuilds on saves pipes the app's standard error in human mode too and writes
it on to the terminal: byte for byte on Unix, line by line on Windows, whose
console refuses bytes that are not UTF-8 (a line over 64 KiB is written as
several lines there).

### From the command line

`flui drive` makes one call of a running app and exits; only `flui drive references` asks none, and answers from the
project in the working directory. Every method of the
agent protocol is a command, `flui drive <group> <member>`, and its flags are
the method's parameters:

```bash
flui drive window snapshot                                  # the accessibility tree, as an outline
flui drive element locate --role button                     # - button "Increment" [ref=e5@7f2m] …
flui drive element tap --name Increment                     # by name, role, identifier or value
flui drive element type-text --identifier email --text a@b.c
flui drive wait until --appears "role=label,name^=Saved"    # exits 1 when it never does
flui drive window screenshot -o shot.png                    # what the window presents, as a PNG
flui drive clock set --step-ms 16
flui drive app reload
flui drive call wait.until --params @wait.json              # any method, its parameters as JSON
```

An element is named by the handle the outline prints (`e5@7f2m`), by its
parts, or by a locator: criteria joined by commas, `name=Save` for the whole
text, `name*=Save` for a part of it, `name^=Save` for its start, a text with a
comma in quotes, and `checked`, `disabled=false`, `focused`, `nth=1`, `first`
and `last`. A parameter with no short form takes the protocol's JSON, in place,
from a file (`@FILE`) or from standard input (`@-`). `--window` may be left out
when the app has one, but not beside a point (`--at`, or one in `--actions`) or a place in a log
(`--since`): the window's handle says which run of the app the place is in.

Each handle printed ends with a mark of the run it is of (`e5@7f2m`), and a command takes it as it was
printed. After a restart of the app or a reload of the page the handles read before are refused
`stale`: read them anew.

The command finds the session as `flui mcp` does. It connects as an observer
where the call only reads, so it works beside a `flui mcp` or a test that drives
the app, and as the driver where the call acts. The answer goes to standard
output, elements as the lines `flui mcp` gives a model and the rest as indented
JSON, or with `--json` as a `drive.answer` event; the
app's refusal is a `drive.error` event with the protocol's error object. It
exits 1 when the app refuses the call, a wait runs out, an audit finds a defect
or a reload fails to build. Ctrl-C withdraws the call from the app: one it had not
begun is never made, and the command says which it was and exits 130.

What a call leaves in the app (an animation clock's rate, a frame-time span, a
key held down) belongs to the connection that made it and goes with it, so a
command that would only change such a hold is refused, with exit code 2, before
anything is sent. A drive session keeps one connection for the commands after
it:

```bash
flui drive session start &                                  # prints a line once it drives the app
flui drive clock set --rate 0                               # stopped, and stays stopped
flui drive window screenshot -o shot.png
flui drive session holds                                    # what the commands left
flui drive session stop                                     # lets all of it go
```

While it runs, every command of the same project goes through it, one after
another in the order they came, except `flui drive app reload` and `app process`,
which the run answers. A command that comes while it starts waits up to two
seconds for it. The app's driver's seat is taken meanwhile. It runs until it is
stopped, interrupted with Ctrl-C, or the app goes: a restart lets go of
everything anyway. With `--json` it writes a `drive.session` event when it
starts and when it ends. Two holds are no use to it, since their events go to
the connection that asked: `flui record` keeps a recording's rows, and
`flui drive wait until` waits for a change.

A session writes down what was done in it, and the trace becomes a test:

```bash
flui drive session start --trace login.flui-trace --keep-text &
flui drive window snapshot                                  # - button "Sign in" [ref=e12@7f2m] …
flui drive element tap e12@7f2m
flui drive wait until --appears "role=label,name^=Welcome"
flui drive session stop                                     # ends the trace
flui drive trace show login.flui-trace                      # what each step did, and which failed
flui drive trace codegen login.flui-trace -o tests/login.rs # the same, as a Rust test
flui drive trace replay login.flui-trace                    # the same, in the app that runs now
```

`trace show` reads a trace without the app. Each act, wait and failure is a line:

```text
 step        at      took
    4    2.066s    0.071s  element.tap button "Sign in" (e12)
    6    2.306s    5.001s  wait.until label [name starting with "Welcome"] appears
                           ! the wait ended unsatisfied after 9 frames
```

`--step 6` shows one of them: its answer, the elements the window held before it, and
the lines of those it changed, with a `-` before what was and a `+` before what came. A trace
that keeps captures has a picture of the window for each, and `--step` says in which file. `--json`
gives both as one event.

The test is a scenario of `flui::testing`, the form a widget's own test has:

```rust
fn login<C: Connection>(t: &mut Tester<C>) {
    t.tap(&find::button("Sign in"));
    t.expect(&Find::from_locator(…), matcher::exists());
}
```

It runs on the package's own binary, which it starts through `flui-driver`, unless
`--launch` gives another expression. With `--root shop::app`, a function that answers
the application's view, it runs in memory, with no window and no waiting for real time.
The test asks for a window of the size and scale the session had.

An element that was named by its handle is found by what tells it from the others in the
window: its identifier, its role and name, or those of what it stands in, such as the
"Delete" of the list item with "Alice" in it. A wait that held is an assertion. A
command that cannot be written, such as one that failed, is a comment with its reason.
The file is never written over.

A replay does each command again and exits 1 at the first answer that is not the
trace's, naming both. Start the app again before it: a replay begins where the
trace did.

Without `--keep-text` a trace holds none of the text the app shows and none that was
typed, but it keeps the names a command itself gives, as in
`--appears name=Saved`. An element named by its handle is then found only by its
identifier or its role. `--keep-captures` keeps the pictures alone: the screenshots that were
taken, and the window around each act, wait and failure.

#### Finding what nobody tried

`flui drive explore` needs no running app and no test. It builds the project, starts the app and
taps, types, swipes, presses keys and does what a screen reader is offered in it, led towards the code no
step has reached yet, until
something goes wrong: the app panics or hangs, its log tells of a failure, input is left held, or a
control that offers a press cannot be pressed. A button or a command that takes arguments is given the least and the
greatest of each, one between, a text that is not ASCII, and what it found names the argument and its value.

```bash
flui drive explore                                          # 300 steps, until the first failure
flui drive explore --for 10m --failures 3                   # longer, and past the first
flui drive explore --avoid 'name="Sign out"' --seed 7       # leaves a button alone
flui drive explore -o tests/basket.rs                       # writes what it finds as a Rust test
```

What it finds is shortened first: the app is started again and again, until no step can be left out.
It prints the steps that are left, how often they fail, the taps that did nothing at all and the operations the app
refused with all the values they were given, and exits 1
where it found a failure or the app did not start. Every screen on the way is audited too (`audit.screen`): each
kind of defect is told once, with its element and the shortest way to it, and changes no exit code. Each different screen
is audited once more with text of twice its size, and a panic that brings on is a failure like any other. With `--json` that is one `drive.exploration` event.
Ctrl-C ends the search and tells what it found by then. `--example` and `--package` explore another binary
of the workspace in the directory of its package, with its own identifier, assets and `[platforms]`, and what
follows `--` is handed to the app.

It opens the app's windows on this desktop and does what the app's buttons do, so start it where that does
no harm, or name what to leave alone with `--avoid`.

An agent asks a `flui run --agent` of the same project for it: `app_explore` of `flui mcp`, or
`flui drive app explore`. The run builds the sources as they are and explores processes of its own, one
exploration or check at a time, for `seconds` (30) and up to a minute more to shorten what it found. The answer has
the failure, the steps to it and the source of a Rust test, and the defects of the screens it came by. An exploration nobody waits for any more is
ended. A run that serves no run endpoint (`--no-hot-reload`, `--release`) has no `app_explore`, and one that
starts the app on a device, in a simulator or in a page answers `not_supported`. The app the agent is
connected to goes on as it was, one that keeps a single instance too: a process a driver starts runs beside it.

### Looking into a running app

`flui inspect` opens the inspector beside an app started with `flui run --agent`:

- **The tree** on the left: the widgets, the render objects, the layers or the semantics. The widgets
  listed are those your code made; "Library widgets" adds what they are built of.
- **The picture** in the middle, as the app shows it. A click selects the widget in front there, and a
  second click at the same place the one behind it. The selected node is outlined, and the one under
  the pointer is tinted, in the tree as well.
- **The properties** on the right: those of the selected node, with the line of code that made its
  widget, and those of the render object it became. While the tree lists the layers or the semantics,
  those of the layer or the semantics node that belongs to it as well. The heading of each leads to it
  in its own tree. A node stays selected as you go from one tree to another.

"Time line" in the bar shows the work of the window in place of the three panes, under the strip of its
frames. While "Record" is on, the app times every build, layout and paint of the window, the passes over
its tree, the semantics and the making of the scene, and the inspector draws them as nested bars on one
axis of time, under the steps of the raster and the passes of the GPU of each frame. Where that work,
without the raster and the GPU, goes on past the display's period, the chart is tinted. While "Follow"
is on the chart shows the last frame that had something to do, fit to the pane. A frame clicked in the
strip is shown in its place, if it was recorded, until "Follow" is pressed. A wheel zooms around the
pointer and a drag moves the chart; Page Down and Page Up go from one such frame to the next, passing
over the turns of the window that had nothing to do, Home shows all that is still kept (the oldest
frames go once a quarter of a million events are held) and End follows the app again.

Over the steps of the raster and the passes of the GPU stands a row of the inputs. Each is as long as it
waited: from when the platform observed it until the first frame that the app says followed it was drawn. It
tells how much of that the owners were at no work: they waited for the display, or a handler of the app
ran. A move of a pointer is a point, and so is an input that more than five seconds without work came
after: most often it changed nothing. The last 16 384 inputs are kept.

Under them are two rows of memory: the Rust heap after each frame, in an app built with the `heap-count`
feature of `flui`, and what the engine held on the GPU, where its backend counts that. Each goes from the
least to the most the recording holds, and what was held for less than a pixel is drawn as one.

Under the chart, "Frame" tells the bar under the pointer, or the one a click chose, with what it timed, how long
it took, the frame it belongs to and, for a view, the line that created it; how the time of that bar's
frame splits into build, layout, paint, semantics, the scene, the rest, raster and GPU, a redraw of it
left out; and the seven widgets, render objects or passes that took the most of it by themselves,
without what they held. With no bar pointed at or chosen the last two are of the last frame on the
chart. What was recorded stays on the screen once "Record" is off, and the next recording begins an
empty chart; an app that records nothing times nothing.

The tables beside it are of the frames that are on the chart, one or all that is kept. "Slowest" lists them, the
slowest first, by the longest of a frame's three stages: the work of the widgets, the raster and the GPU run beside
one another, so each has the time the display gives a frame to itself. A click on "Work", "Raster" or "GPU" goes by
that one. A row names what the stage spent the most time on, with the line that created a view, and tells how late
the frame was; the line above counts the late ones. "Heaviest" tells what the time of all of them went to and lists
each kind of work on each widget or render object, and each step of the raster and pass of the GPU by its name: how
often it was done, how long it took by itself and with what it held. "Call tree" lists the same under what held it; a
call that is the only one its holder made stands beside it, and the way that took the most time is open
when it is first listed. "Events" lists every piece of work in the order they began. In all but the "Call tree"
a click on a column's name sorts by it. A click on a row chooses the longest piece of work it stands
for on the chart, and "Go to its frame" then shows its frame.

"Save" writes what was recorded so far to a file. `flui inspect --profile FILE` opens it, here or on another
machine, with no app: the same chart, tables and memory, all of the recording shown at first.
`ui.perfetto.dev` and `chrome://tracing` open the same file. It holds the names of the app's types and the
paths of its sources.

It only reads, beside a person, a test or a `flui mcp` that uses the app, and it follows the app's
frames, and what the app tells a screen reader while the semantics are listed, until "Live" is off. A
widget that was rebuilt and draws the same is read with the next frame. An app that was closed stays on
the screen, and its next run is looked into by itself. A web page, a phone and an emulator are looked
into the same way: the window is on this machine.

`flui inspect --trace DIR` opens a trace in place of an app: the one that `flui drive session start
--trace`, `flui mcp --traces` or a test left, here or on another machine. It starts at the first step that
failed.

- **The steps** on the left, each in words with how long it took and why it failed. "Readings" adds those
  that only read the app, and "Elements" lists the elements of the window in their place.
- **The window** in the middle as it was before the step or after it, the element the step was about
  outlined. A trace holds the picture where it was recorded with `--keep-text` or `--keep-captures`; of
  any other the boxes of the elements are drawn.
- **The step** on the right: what the app answered, and a line for each element it changed, which leads to
  that element.
- **All the steps** at the bottom, as bars that are as high as the step was long, the failed ones in red. A
  click, a drag or the arrow keys go through them, from before a step to after it and on to the next.

The inspector is built from the FLUI sources the project depends on, so the first call takes as long as
building an app, into `target/flui-inspector`. A FLUI from a registry has no sources of it. Where no
window can open, [`flui drive`](#from-the-command-line) reads the same: `window snapshot`,
`inspect widget-tree` and `window screenshot`.

### Recording

`flui record <file>` writes what a running app's UI runtime applies (its
input, the gesture decisions it reached and the preference revisions it took)
to `<file>` as an input recording, the JSON Lines that `flui-testing` reads
(`RecordingReader`) and replays (`ReplayableRecording`); `-` writes it to
stdout. It finds the session as `flui mcp` does and connects as an observer,
so it records beside a `flui mcp` that drives the app. `--window w3@7f2m` names the
window whose runtime is recorded (left out when the app has one). Text the
rows carry is redacted unless `--keep-text` keeps it, and a replay refuses a
redacted row. Ctrl-C stops the recording, and closing the window ends it;
either way the file ends with its `end` row. A reader that falls behind loses
rows, which a `gap` row counts and the command reports; a replay refuses a gap
too. A recording cut off, because the app went, keeps its rows but fails the
command: it has no `end` row, so a replay refuses it.

`--native <dir>` records what the platform backend was handed too (the native
layer, where the app journals its backend: a native debug build). Each stream
the backend journals (its pointer registry, the loop's and a window's delivery,
the system reads, a window's snapshots) goes to `<dir>/<n>.jsonl` as a native
recording, the JSON Lines `flui-native` replays, its header naming every device
its rows read; `<dir>/index.json` names each file's stream, backend, rows and
lost rows. A stream that lost rows keeps a `gap` line where it lost them, and a
replay refuses the file there.

## Checking an app in one run

`flui check` answers what is wrong with an application and where it is slow, with no test written and
no app running beforehand. It builds the project, starts the app and explores it as
[`flui drive explore`](#finding-what-nobody-tried) does. It audits each screen the steps lead to (`audit.screen`),
and each different one once more with text of twice its size, as a person has it who set that in the system.
After each step it asks the app what the
step cost (`perf.stop`); what the audits cost the app is not counted. A step the
exploration hurries past, without waiting for the app, is measured together with the one after
it. The step a run of the app ends with, such as the one that fails, is not measured, nor are the
first frames of a window a step opens: its span begins once the step is over. It prints
one report:

```bash
flui check                       # 200 steps or 45 seconds of steps, whichever ends first
flui check --for 2m --seed 7     # longer, by other steps
flui check --example gallery     # an example, with the features it requires
flui check --min-score 80        # exits 1 under 80, for a script
flui check --save base.json      # keeps the report
flui check --against base.json   # what is new since, and exits 1 for that alone
flui --json check                # the whole report as one `check.report` event
```

The report of an application with a panic behind one of its buttons, less the lines that say how
often the steps failed:

```text
acceptance_app_faults: 75 of 100, failing
108 steps, 4 screens, 482 frames in 41 s

  Failures  20/40  1 found
  Speed     30/30  frames ran 0.0 ms late a second (smooth under 5, disturbing from 10)
                   95 of 100 frames under 6.5 ms, the longest 15.3 ms
                   a step's window named no one refresh period: its frames are judged against 60 Hz
  Screen    20/30  2 defects
  Memory    20/20  2 ways there and back, repeated: none left 4 KiB or more each time

FAILURES
callback_panic: injected fault: pressing Save note panics
  1. tap button "Save note"
```

The score has four parts:

| Part | Points | What costs them |
|------|--------|-----------------|
| Failures | 40 | 20 for each failure of the exploration: a panic, a hang, a failure in the log, input left held. The steps that reach it are shortened, as `flui drive explore` shortens them. |
| Speed | 30 | The time frames ran past their refresh period for each second measured. Under 5 ms a second all 30 stay and at 10 ms half are left, the two bounds Apple gives for its hitch time ratio; at 20 ms none are. A span keeps its 64 longest frames: where a step presented more and all of those ran late, the report says the late time is a floor. A span that names no one refresh period is judged against 60 Hz, and the report says so. |
| Screen | 30 | 5 for each defect `audit.screen` finds on a screen the steps led to: a control with no name, too small a target, text cut or of low contrast, a control no key reaches. A defect is one rule in one wording, whatever its measures and however many elements and screens show it. One that only larger text shows counts as another does, and the line says how many are of those. The rules an audit could not run are named. |
| Memory | 20 | 10 for each way there and back that leaves memory behind each time it is gone. |

A part that could not be judged (speed where no frame was measured, the screen where the app answered
no audit, memory where no way led back or the app does not count) is left out, and the score is taken
over the others, to 100. 90 and above is `good`, 50 and above `needs work`, under 50 `critical`,
and a run with a failure is `failing` whatever
its score.

Under the score each finding has the step that shows it and the place it points at:

- **Slow steps** name the step by its number among those of the check, what it did, how late its
  frames ran, and what the longest of them spent the most time on: a build with the line that creates the
  view, a layout, a paint or the semantics. An application that tells no time line has the view whose
  builds took the longest in the step.
- **Most build time** lists the views by the time their builds took over the whole run. A view of
  the application that built three times or more because its parent did, and was never skipped,
  is named with what lets it be skipped: `#[derive(ViewValue)]` on a field's type, `PartialEq` on
  an enum, `should_skip_rebuild` in a hand-written `View`. A view of a crate named `flui` or
  `flui_…` other than the package checked is taken for the framework's and not named.
- **Elements to spare** names a place of the application whose widgets another shape shows alike with fewer
  elements, where one screen has 50 of them or more to spare. An element costs its creation, its removal and its
  memory. Two shapes are found. A chain of wrappers that one source file states in the order of a margin, a
  size, a colour, a padding and an alignment is one `Container`: `SizedBox > Align (src/orders.rs:88:13): 1000
  times on one screen, 1000 elements too many`. A `Row` of a fixed height, whose three cells or more stand each
  in a `SizedBox` or an `Expanded` for their width, one `Expanded` at least, is a `Grid` whose `columns` hold
  the widths; a cell that has to fill its column keeps its `SizedBox` and is not counted. A wrapper may count in both. They cost no points,
  and only the report of the command names them, not the answer of `app.check`. The trees of a screen are read
  to their first 4096 nodes, and as often as a twentieth of the check's time allows, so a place further down may
  go unnamed.
- **Memory that stays** names each way there and back that left more on the heap every time, by its
  steps and the bytes a time: `about 22.1 KiB stay each time: tap button "Archive", then tap button
  "Cancel"`.
- **Screen defects** carry the rule, the element, what `audit.screen` says of it, the most elements one
  screen showed it on and the shortest steps to it from a start of the app. The steps to one that larger text
  alone shows end in `set the text to 2 times its size`.
- **Controls that did nothing** are the taps after which no code ran and the tree stayed as it was.

The last line is the command that takes the same steps again. The same seed takes the same steps
only while the application stays as it is. `--for` bounds the steps; the ways there and back are then
repeated for as long again at most, and a failure found is shortened for as long again at most,
each failure for itself. The steps to the defects are shortened in 30 seconds at most, less what the
failures took.

The ways repeated are those the steps found: from a screen to another and back to the first as it was,
a dialog opened and closed among them. Each is gone 10 to 50 times, so what a cache fills with the first
times is not taken for a leak. A way is said to leave memory behind where that goes on at the same pace,
4 KiB a time and more. One that is not told in the time is counted under the score and costs nothing.
What does not grow by about the same each time is not found: a list whose storage doubles now and then,
or a screen that keeps what it holds until it is replaced by the next one.

What counts is what the Rust code of the application and of FLUI holds. The heap the system counts holds
the graphics driver's buffers too, which grow by megabytes as it warms up. So the check builds with the
`heap-count` feature of `flui`, whose allocator is the system's with a counter: the first check after a
`flui run` compiles the crate `flui` and the application again, and later ones do not. An application with a
`#[global_allocator]` of its own does not build with it: each check shows that error, builds again as it is,
and does not judge the memory. Nor does it for one that names `flui-app` and not `flui`.

`--save FILE` keeps the report, and `--against FILE` holds a later check of the same application
against it: before a change and after it, or on every run of a branch against the one of `main`.

```text
SINCE THE EARLIER CHECK, WHICH SCORED 95
  frames ran 0.2 ms late a second, 0.0 ms then
  new failure: callback_panic: injected fault: pressing Save note panics
  defect not seen this time: target_size: this button's hit region is 62.92 × 16.8 logical px, …
```

Such a check exits 1 for a failure or a kind of defect the earlier one had not, or a way that leaves
memory behind and did not then, and not for those it had; `--min-score` holds beside it. A failure
is told as `flui drive explore` tells one from another.
A defect that showed with larger text alone, and shows without it now, is a new one; the other way round it is
not. A kind of defect is a rule and its wording without the place, the size and the colours of the
control, so a button that moved is not a new one. Where the wording names the control by its role
alone, as `unnamed` does, one more button of the kind is no new kind: it is shown as "on more
elements" when one screen holds more of them than before, and fails nothing. A text a rule quotes is
part of the kind, so one the application takes from changing data reads as new.

A change that leads the steps to a screen the earlier check never reached shows that screen's old
defects as new, and what was "not seen this time" need not be mended. The rules a check never ran are
named and not compared. The frame times are shown and fail nothing: they are the machine's as much as
the application's. A check that ended early exits 1 and keeps no report, and `--save` does not take the file
`--against` reads: keep a new one with a run of its own once what is new is accepted.
A way is told as new only where the earlier check saw the same steps leave nothing behind. One it had not
repeated, or not for long enough, is shown as one that may be as old and fails nothing.

The times are those of the build `flui run` makes, a development build, and each build of a view is
timed while the check runs, so a frame costs more here than in a release: a time is not to be
quoted as the app's.

### A check for an agent

An agent asks a `flui run --agent` of the same project for a check: `app_check` of `flui mcp`, or
`flui drive app check`. The run builds the sources as they are and checks processes of its own, as it does
for `app_explore`, one of the two at a time; the app the agent is connected to goes on as it was. It takes
`seconds` (30), `seed` and `avoid`. The ways there and back are repeated for as long again at most, and each
failure found, 5 at most, is shortened for up to 20 seconds.

The answer has the score and its four parts, the failures each with its steps and the source of a Rust
test, and the first 8 entries of every other list, with how many are left out. Under `since` it says what is new
since the last check of this run that was asked for with the same parameters, went on to its end and was not worse
than the one it was held against itself. So a check before an edit and one after it show what the edit changed, and
what it broke is new in every check until it is mended. Two checks need not reach the same screens, so a defect
told as new may be an old one that the earlier check did not come to. `afresh` drops the earlier check and holds
later ones against this one, for a change that is meant or a defect that is known. A check that ended early or
stopped at its failures is no measure for the next, as `cut_short` or a note under `failures` says: an application with 3
known failures has no `since` until one of them is mended. The run keeps these reports in memory alone.

As for `app_explore`, a run that serves no run endpoint (`--no-hot-reload`, `--release`) has no `app_check`, and one
that starts the app on a device, in a simulator or in a page answers `not_supported`.

## Frame times across runs

`flui perf record <file> --scenario <name>` measures the frames a running app
presents, from its start until its standard input gives a line or ends: press
Enter, or close the pipe once a script's steps are done. It finds the session
as `flui mcp` does and connects as an observer, so it measures beside a
`flui mcp` that drives the app; `--window w3@7f2m` names the window (left out when
the app has one). The window's `perf.stop` report is appended to `<file>` as
one line of JSON with the scenario, `--run`, `--platform` and `--commit`. A
frame time there is the work of the thread that builds, lays out and paints the
frame; raster and present are not in it. A window whose animations move only its
motion tracks shows its scene again with no such work: the line the command
prints and the report's `track_ticks` count those draws apart, with the ones
that were due and did not come.

`flui perf trend <file> --history <dir>` judges each of `<file>`'s records
against the records of the same scenario and platform from earlier runs: every
`*.jsonl` in `<dir>` and its subdirectories, one file per run. A record whose
90th-percentile frame time is over the 95th percentile of that history's last
30 runs is slower; with fewer than 20 earlier runs it is only recorded. The
command prints a Markdown table of every record, appends it to `--summary
<file>`, and warns for each slower scenario, as a GitHub workflow command with
`--github`. It fails when `<file>` cannot be read or the summary or the terminal
cannot be written, never on a frame time:
a shared machine's frame times move from run to run. The nightly workflow runs
both on the acceptance application (ADR-0396 §4).

## What rebuilds, and why

`flui perf views` counts what each view of a running app builds, from its start
until Enter or the end of its standard input, and prints the ones whose builds
took the longest:

```text
View           Builds  Skips  Own ms  Why                                  Not compared  Created at
EditableText        5      0    1.37  parent_update 4, dependency_change 1  controller    src/text_field.rs:308:28
Notes               4      1    0.54  signal_change 4                      hand_written
```

- **Builds** and **Skips**: how often it built, and how often its parent handed
  it an equal view, which built nothing.
- **Own ms**: the time its builds took, without its children's. Comparing views,
  `did_update_view` and render objects are in no view's time.
- **Why**: what asked for the builds: its state, a signal, an inherited value, an
  animation, or its parent.
- **Not compared**: what keeps an unchanged view from being skipped when its
  parent builds. A field's name says that its type has no comparison:
  `#[derive(ViewValue)]` on the type, or `PartialEq` on the view, gives it one.
  `hand_written` is a view with its own `impl View`, which overrides
  `should_skip_rebuild` to be compared, `always_rebuild` one that
  declines, `enum` an enum without `PartialEq`.

It finds the session as `flui mcp` does and connects as an observer. `--top`
names more views or fewer (20, at most 64), `--json` prints one `perf.views`
event, and an agent reads the same from `perf_stop`. A release build of the app
names no places and no fields.

## Testing

`flui test` builds the project's test programs with cargo and runs each test in a process of its
own, as many at once as the machine runs threads.

```bash
flui test                       # every test, those that failed last time first
flui test --failed              # only those that failed when they last ran
flui test settings              # the tests whose names hold `settings`
flui test --unit                # inside the library and the programs; --integration: in tests/
flui test --timeout 30          # stop a test after 30 s (300 without it) and fail it
flui test --retries 2           # run a failed test again, and name one that then passes
flui test --fail-fast -j 4      # four at once, none after the first failure
flui test --shard 1/3           # the first of three parts, one per machine
flui test cart -- --nocapture   # what follows `--` goes to the test harness
flui test --watch               # after each save, the tests it reaches; key a runs all, q ends
flui test --junit report.xml    # the run as JUnit's XML too, for a CI service
flui test --coverage            # which lines of the project no test ran
flui test --bless               # take the golden pictures that are missing or differ
flui test --review              # look at each that differs, and accept or refuse it
flui test --review --page r.html  # the same, with the pictures side by side in one HTML file
flui test --goldens             # fail a golden this machine cannot verify, for CI
```

- A test that hangs is stopped at its limit with the processes it started, and the rest go on. One
  that aborts is named, with how its process ended. A program with `harness = false` has no limit.
- A failure is printed as it comes, with the last 64 KiB the test printed. The failed tests are
  listed again at the end.
- Ctrl-C stops what runs, a build included, and says what ran.
- A name that no test holds fails the run with exit code 4, so a misspelt one is not a pass. Of the
  parts of a `--shard` the first says so. `--failed` lets it pass, since the test may be mended.
- What follows `--` goes to the test harness: `--exact`, `--skip`, `--ignored` and
  `--include-ignored` choose tests, `--test-threads` is `-j`, `--show-output` shows what a passed
  test printed, and `--nocapture` runs one test at a time, so their output does not mix. `--list`
  and `--help` print the harness's answer and run nothing. `--quiet`, `--format`, `--color`,
  `--logfile` and `--shuffle` change nothing, since the report is the run's own. Any other flag goes
  to the process of each test.
- Documentation examples follow the tests, built and run by `rustdoc`: they have no limit and are
  not retried, and `--fail-fast` ends them after the crate whose example failed.
- Tests start through the runner cargo's configuration names (`target.<triple>.runner`). Where
  `build.target` names another machine, cargo runs those tests itself: `--timeout`, `--retries`,
  `--fail-fast` and `-j` are not for them, and `--failed` and `--shard` are refused.
- A test reads no input: one that asks for the terminal, as a `sudo` runner that wants a password
  does, is stopped and fails.
- A test sees no global another test set. One that starts a server on a fixed port, or writes a
  fixed file, still meets the tests beside it.
- `--junit` writes the report of a run that failed too. One whose tests do not build, or that was
  stopped, holds an `<error>`, so that no CI service shows it as a pass. The report of an earlier run
  is removed at the start. A golden that this machine could not verify is a property of the test that holds it,
  `<property name="flui.unverified" value="tests/goldens/card.png"/>`: that test passed and verified nothing of it.

### Golden pictures

A test holds a frame against a picture in the repository by `t.settle().golden(&goldens!(), "card")`
(`flui`'s feature `golden`). `flui test --bless` draws the pictures that are missing or differ into
`tests/goldens/`, and the first one also writes `goldens.toml` there: the adapter it drew on, which
is one that draws in software where the machine has one. Later runs draw on the adapter that file
names, so a picture taken on one machine holds on another with the same drivers, exactly:

```text
●  Goldens: 1 matches, 1 differs
│
●    differs: tests/goldens/dark.png

●  1 change waits: flui test --review
```

`flui test --review` runs no test. It shows each change with its numbers and files, and asks:

```text
1/1 golden tests/goldens/dark.png
    held by     dark_card in cards_it of shop, left 2 minutes ago
    dark differs from /home/a/shop/tests/goldens/dark.png: 1204 of 480000 pixels beyond 0 per channel, largest channel difference 61
    before      tests/goldens/dark.png
    after       target/flui-pending/5c1f0a9e77d03b12/9f31c05ad2e4b771/candidate.png
    difference  target/flui-pending/5c1f0a9e77d03b12/9f31c05ad2e4b771/difference.png
    [a]ccept [r]efuse [s]kip [p]age [q]uit > a
    taken: tests/goldens/dark.png
```

What is accepted is the picture shown, byte for byte, and not what another run would draw. A change whose
picture was edited since is not taken: run the test again. Layouts that `expect_layout` holds wait and are
taken the same way, the first one of a project too. Under CI or without a terminal the changes are listed,
nothing is taken, and the command exits 1 while any waits. A change whose test is gone waits until you refuse it.

`p` writes what waits to `target/flui-pending/review.html` and asks again, and `--page FILE` writes it to a file of
your choice ahead of the questions. The page is one HTML file: before, after and difference side by side, where in
the whole picture that is, the lines of a layout that differ, and the numbers. It runs no script and loads nothing,
so a CI job can keep it as an artifact. It is at most 16 MiB: a change whose pictures do not fit says so.

Scripts and agents have the same without questions: `flui drive references list`, `show --id <id> -o shown.png`,
`accept --ids <id>…` and `refuse --ids <id>…` need no app that runs. `accept` and `refuse` answer for each change and
exit 1 when one was not taken; Ctrl-C stops them between two files, and they print what they did. Where `CI` is set they
do nothing. A list has 100 changes, with their files by their whole names, and says how many more are `omitted`:
`list --after <id>`, with the last one, goes on. The list and what the two answer name the project.

With `cargo nextest`, name the store in `.cargo/config.toml`:

```toml
[env]
FLUI_PENDING_REFERENCES = { value = "<your target directory>/flui-pending", relative = true }
```

The failure of the test names the frame, the picture and their difference as files. A machine
without the named adapter verifies nothing and says so: the tests pass, or fail with `--goldens`.
Where `goldens.toml` has a `[likeness]` table (`beyond = 6`, `drift = 4.0`), a picture drawn there still has to
look like its reference, or its test fails.
`--json` tells `test.goldens`, `test.waiting` and, with `--review`, a `test.candidate` for each change, a `test.page` for a page and a `test.unreadable` for each slot
it cannot read.

### Lines no test runs

`flui test --coverage` tells how many of the project's lines the tests ran, and in which files the
others are:

```text
◇  The tests ran 75.0% of the app's 24 lines
│   85.7%  src/lib.rs   13-15
│    0.0%  src/main.rs  3-5
│  Report: /home/me/counter/target/flui-coverage/lcov.info
```

The report is in the format of `lcov`, which editors and coverage services read. It names files from
the root of the workspace; `--coverage=FILE` writes it elsewhere.

- It needs the toolchain's own LLVM tools: `rustup component add llvm-tools`. `LLVM_PROFDATA` and
  `LLVM_COV` name others.
- The packages of the workspace are built to count, beside their ordinary build. What they depend
  on, FLUI included, is not built again, and is not in the report. Until the next build the
  project's program in `target/debug` is the one that counts: started by hand, it writes a
  `.profraw` file where it runs. A profile's `lto` is off for the run, so where `--release` sets
  one, what the packages depend on is built for it once.
- A file that no test comes near is in the report with none of its lines run.
- What a program that a test starts runs is counted, where the program is the project's.
- Code for tests alone is left out: what is under `#[cfg(test)]` or `#[test]`, the modules declared
  so, and the files in `tests/`. So is what a build script writes into cargo's directory.
- Documentation examples run and are not counted. A procedural macro counts where its own package's
  tests run it, not where the compiler does. A test that aborts, or is stopped at its limit, counts
  nothing, since the counts are written as a process ends.
- With a filter, `--unit`, `--shard` or `--failed` the lines are those of the tests that ran. A run
  with failed tests reports too, and keeps its exit code; that of a report that cannot be written is
  1 where the tests passed.
- `--json` tells `test.coverage`, with the lines of each file that did not run.
- Tests for another target (`build.target`) are refused.

### Running tests as you edit

`flui test --watch` runs every test, then waits. A save builds the tests, and those of the programs
cargo wrote anew run: an edit in `tests/cart.rs` runs that file's tests, one in a package the project
depends on by path runs the tests of whatever is built of it, documentation examples with them. A
filter and the other options hold for each run.

- The package's own program counts for the tests in `tests/`, which may start it. A test that starts
  the program of another package is not reached by a save there: `a` runs it.
- A file that is not built, a snapshot, a picture or a case that shall not compile, runs the tests of
  its package. A second save of the same content runs none.
- A save of a source, or `a`, while tests run ends them, a build included, and the sources as they
  are then are built and run.
- A test that failed and is out of a save's reach is named after each run until it passes.
- Another file that changes while tests run may be a save, and starts one run more. If it changes in
  that run as well, or within a second after it, it is taken for a file the tests write, as a log of
  the watch inside the project is; so is a file made while they run. That is said, and by `--json` in
  `test.written`. Save it once the watch has waited for a second, and it starts a run.
- A source the tests or a build script write with other content each time starts them for ever. Such a
  file belongs under `target` (`CARGO_TARGET_TMPDIR`, `OUT_DIR`).
- `a` reads the project again as well: a package that is new under a pattern of `members` is found so.
- Files under `target`, hidden files and an editor's backups are not watched.
- Without a terminal it takes no keys, nor on Windows, where Ctrl-C ends it.
- `--json` tells `test.watch` when it waits and `test.change` when a save starts a run.
- The tests for another target (`build.target`) all run after each save, since cargo runs them.
- It goes with neither `--failed`, `--shard`, `--junit` nor `--coverage`.

## Building

```bash
flui build desktop --release                # this machine's binary
flui build desktop --release --pgo          # the same, optimized for the way its tests use it
flui build macos --release                  # .app bundle on a Mac, signed with [signing.apple]
flui build macos --release --notarize       # the same, notarised by Apple, so a downloaded copy opens
flui build macos --universal                # arm64 + x86_64 binary fused with lipo (not bundled or signed)
flui build ios --release --ipa              # the archive App Store Connect and TestFlight take
flui build ios --simulator <UDID>           # native app for one simulator
flui build ios --lib --universal            # XCFramework instead of an app
flui build ios --dry-run                    # how the bundle is signed; compiles nothing
flui build android --release                # APK signed with [signing.android], no Gradle needed
flui build android --release --aab          # and the app bundle for Google Play
flui build windows --release --msix         # MSIX package, identity from flui.toml
flui build linux --release --appimage       # one executable file, started without an installation
flui build linux --release --flatpak        # a sandboxed package `flatpak install` takes
flui build web --release
flui build desktop --example counter   # inside the FLUI checkout
flui build desktop --package my-app-host
flui build desktop --output dist/
```

Selector conflicts (`--lib` with `--example`, `--simulator` on a non-iOS
target, `--universal` without `--lib` on iOS) are rejected before any build
starts. Every build ends with the artifact list and `Built in N.Ns`.

An Android build compiles the project's library as a `cdylib` with `cargo ndk` (the
`android_main` that `#[flui::main]` writes in `src/lib.rs`) and packages it with the SDK's build-tools:
`aapt2 link` on the scaffolded manifest (with the version from `[app] version`
and `extractNativeLibs="false"`), the library stored under `lib/<abi>/`,
`zipalign`, and `apksigner`. `cargo ndk` links with the NDK the build resolves
(`ANDROID_NDK_HOME`, or the newest under the SDK's `ndk/`), and a Gradle
project strips with the same one.

The APK's `versionName` is `[app] version` and its `versionCode` is
`[app] build` when `flui.toml` declares it, else
`major * 10000 + minor * 100 + patch`, so a version with a minor or patch above
99 is refused when `flui.toml` loads. The Apple bundles state the same build
number as `CFBundleVersion`. A release build of a pre-release (`1.4.0-beta.2`)
needs `[app] build`: every pre-release and the release would otherwise share
one build number, which a store refuses the second time. A debug build is signed with the debug keystore Android Studio uses
(`ANDROID_USER_HOME`, else `.android` in your home; created on first use). A
release build is signed with the key `flui.toml` names:

```toml
[signing.android]
keystore = "keys/upload.jks"   # relative to flui.toml; keep it out of git
alias = "upload"
```

with its passwords in `FLUI_ANDROID_KEYSTORE_PASSWORD` (and
`FLUI_ANDROID_KEY_PASSWORD` when the key's differs); neither is written to a
file or a command line. A release of an application that names no key is
signed with the debug key, and the build says so: a store refuses it. The result is
`<target-dir>/flui-out/<project>/android/<name>-<profile>.apk`, where
`<target-dir>` is the one cargo uses (`target/` unless `CARGO_TARGET_DIR`,
`build.target-dir` or an enclosing workspace says otherwise). When the project has a
`platforms/android/gradlew`, Gradle builds the APK instead, so an app that
grows Java or Kotlin code keeps working with the same command.

`flui build android --aab` also writes `<name>-<profile>.aab`, the app bundle Google Play takes and
splits into one APK per device. It holds the APK's manifest, version, libraries and assets, states
16 KB alignment for the libraries, and is signed with the APK's key by the JDK's `jarsigner`, so it
needs a JDK where the APK needs only a JRE. `--abi` picks the ABIs both packages carry and may be
repeated (`arm64-v8a`, the default, `armeabi-v7a`, `x86_64`, `x86`); Google Play takes no bundle
with 32-bit libraries and not their 64-bit counterpart, so the build refuses one before it compiles.

`flui build windows --msix` packs the application into `<output>/<name>_<version>_<arch>.msix`
with the Windows SDK's `makeappx` on Windows, or with `makemsix` from Microsoft's
[msix-packaging](https://github.com/microsoft/msix-packaging) tools on another host. It reads the
`flui.toml` of the directory it runs in and refuses, before anything compiles, whatever the project
or the host decides: the identity, the signing key, a missing packager or `signtool`, a logo, an
asset, a URL scheme longer than the 2048 characters of a protocol's name. The package's files are
staged under `<output>/msix/layout/`; `<output>/msix/` is the build's own, marked by a
`.flui-msix-layout` file, and a directory there without it is refused and left as it is. The package is packed and
signed under a temporary name and then moved over the final one, so a tool that fails keeps the
earlier package. It is named by `[app] id` (`_` becomes `-`), versioned `major.minor.patch` from
`[app] version` with `[app] build` as the fourth part (Revision) when it is at most 65535, or `.0`
without one; as for the other packages, a release build of a pre-release needs `[app] build`. The
Store takes only Revision 0, so a Store submission is of a release version without
`[app] build`. A release built after a pre-release that had `[app] build` needs a higher `build`:
the release's Revision is its `build`, or 0 without one, and Windows installs only a higher
version over a lower one. The package declares the URL schemes and file types the linked crates
declare, installs on Windows 10 1809 or later, and holds an x64 executable, the one
`flui build windows` builds. Its logos are `platforms/windows/Assets/StoreLogo.png`, `Square150x150Logo.png` and
`Square44x44Logo.png` when the project has them (each a PNG of at most 1 MiB), FLUI's otherwise.
Who publishes it, and the key that signs it:

```toml
[signing.windows]
publisher = "CN=Example Corp, O=Example Corp, C=US"   # the certificate's subject
certificate = "keys/example.pfx"                      # optional; relative to flui.toml
# thumbprint = "0123…"                                # or a certificate in your store
timestamp_url = "http://timestamp.digicert.com"       # optional; keeps the signature valid
```

`publisher` is the certificate's subject, its names in any order with a `CN`, which the package
shows as its publisher. A `.pfx` `certificate` takes its password from
`FLUI_WINDOWS_CERTIFICATE_PASSWORD`; `signtool` accepts a `.pfx` password only on its command line
(`/p`), so other processes of the host can read it while `signtool` runs. `thumbprint`, the 40 hex
digits of a certificate in the user's certificate store, signs with no password (`/sha1`); name
`certificate` or `thumbprint`, not both. Without `timestamp_url` (passed as `/tr <url> /td
SHA256`) the signature lapses when the certificate expires, and Windows then refuses to install
the package. Only a Windows host signs (`signtool`); elsewhere a key is refused, and a package with
a publisher but no key is left for you to sign. Without a publisher the package is a test package,
which `Add-AppxPackage -AllowUnsigned <file>` installs, and `flui doctor` warns about it. The
build's `--json` result says which it made: its `signing` is `signed`, `unsigned` or
`test-package`.

### Signing iOS and macOS bundles

`flui build ios` and `flui build macos` (and `flui build desktop` on a Mac)
sign the bundle with the certificate `flui.toml` names:

```toml
[signing.apple]
identity = "Apple Development: Jane Doe (XYZ9876543)"  # its SHA-1 hash, or "-" for ad hoc
team = "ABCDE12345"
ios_profile = "signing/Notes_Development.mobileprovision"     # relative to flui.toml
macos_profile = "signing/Notes_Development.provisionprofile"
```

The certificate's key stays in the keychain, so no password is named. The
table takes only these four keys, and each value is checked when the file
loads: `identity` is `-`, 40 hex digits or a common name, `team` ten capitals
and digits.

The entitlements come from the profile and from what the application
declares: the App ID (`application-identifier` on iOS,
`com.apple.application-identifier` on macOS, the profile's prefix and the
bundle identifier), `com.apple.developer.team-identifier`, the profile's own
`get-task-allow`, and `com.apple.developer.associated-domains` with an
`applinks:<domain>` entry per declared associated domain. Before anything
compiles, the profile file is read once (a file over 1 MiB is refused), those
bytes are decoded with `security cms -D` and checked: its platform, its team,
the certificate (it must be one of the profile's `DeveloperCertificates`), its
App ID (a wildcard such as `ABCDE12345.com.example.*` covers the bundle), its
expiry, and every entitlement the bundle claims, a missing one named (an App
ID without the Associated Domains capability is the usual case). An
`identity` given by its common name is first found in the keychain as
`codesign` finds it, by `security find-identity -v -p codesigning`: the one
valid signing identity whose common name contains it, an exact match before
a partial one; none or several are refused. The common name of a certificate
issued to the team (`Apple Distribution`, `iPhone Distribution`, `Developer
ID Application`) ends with the Team ID in parentheses, which must be `team`;
an `Apple Development` or `iPhone Developer` name ends with the person's Team
Member ID instead, so its parentheses are not compared.

The bundle is staged and signed in a scratch directory beside its output and
moved there only once its signature is verified, so a failed signature leaves
the earlier bundle in place. A build stopped while it replaces the bundle
leaves the earlier one in its scratch directory (`.flui-stage-…`); the next
build of that output puts it back when no bundle is there, says so, and
removes the scratch directories of builds that have ended. The bytes checked are written into it
(`embedded.mobileprovision` on iOS, `Contents/embedded.provisionprofile` on
macOS); the code it nests where Apple places code (`Frameworks`, `PlugIns`,
and on macOS `XPCServices`, `Helpers` and `Library/LoginItems`) is signed
before the bundle, never with `--deep`. On macOS the code inside each of those
is signed before it, deepest first and at most four levels down (deeper code
is refused): a
framework's `Versions/*/Frameworks`, `PlugIns` and `Helpers`, a nested
bundle's own places; no symbolic link is followed, so a framework's
`Versions/Current` is signed once. An iOS app extension nests no framework,
and the assets at an iOS bundle's root (`flui_assets/`) are never taken for
code. The entitlements go to the bundle alone, and `codesign --verify --deep
--strict` checks the result. On macOS a certificate adds a secure timestamp to
every code item and the hardened runtime to each main executable (the bundle
and each nested app, extension, XPC service, helper or login item) but not to
a framework or a dynamic library, as Apple's "Creating distribution-signed
code for the Mac" signs them; notarisation refuses a main executable without
it.

- A Simulator build is signed ad hoc, with no device entitlements, whatever
  the table says.
- An iOS device build needs `ios_profile` once it names a certificate, and
  refuses `identity = "-"`, since a device runs no ad hoc signature.
- A macOS build signed with a certificate needs `macos_profile` when the
  application declares associated domains; without domains it signs without a
  profile and claims no entitlement.
- Without an identity a device or Mac bundle is not signed, and the build says
  so, adding that the declared domains' links will not open it.
- When the profile's App ID prefix is not `team`, the build names the prefix
  each domain's `apple-app-site-association` must use.

Every refusal is made before cargo compiles. Signing runs `codesign` and
`security`, so it needs a Mac; elsewhere an iOS build naming an identity is
refused, and `flui build macos`, which stages no bundle off a Mac, copies the
bare executable and says it is not signed, as `--universal` does on any host.
The bundle's `signing` in the `--json` result is `signed`, `ad-hoc` or `unsigned`.

`--dry-run` resolves the same plan and prints it: the profile file read before
the compile, `security cms -D` over a temporary copy of the bytes read and,
for a common name, `security find-identity`, the
places nested code is looked for with the command each item found there is
signed with, then those bytes written into the bundle and the commands that
sign and verify it, shown at the path it is published at, the notes, and the
entitlements plist, which the build writes in its scratch directory. It
compiles, stages and signs nothing. With `--json` it emits `build.start`, one
`build.plan` event carrying that plan, and `build.done` with `"dry_run": true`
and no artifact. Off a Mac the profile is not decoded and a common name is
not looked up, so the entitlements show the team as the App ID prefix and
leave out `get-task-allow`, and a note says the certificate is checked on a
Mac. Reading
what the application declares runs `cargo metadata`, which writes
`Cargo.lock` when the project has none. `--dry-run` is refused for every
other target and with `--lib` or `--universal`.

```bash
flui build ios --dry-run
flui build macos --dry-run --json
```

### Notarising a macOS application

Gatekeeper opens a downloaded application only when Apple has notarised it. `flui build macos
--release --notarize` sends the signed bundle to Apple's notary service with `notarytool`, waits for
it (up to two hours; most bundles take minutes), and staples the ticket to the `.app` before it is
published. A bundle the service refuses is not published, and the error lists what it found. It
needs a Mac, a "Developer ID Application" certificate as `[signing.apple] identity`, and an API key:

```toml
[app_store]
key = "signing/AuthKey_2X9R4HXF34.p8"            # relative to flui.toml
key_id = "2X9R4HXF34"
issuer = "57246542-96fe-1a63-e053-0824d011072a"  # absent for an individual key
```

The key is the one App Store Connect issues under Users and Access, Integrations; Apple gives its
file once. Keep the file out of git: in CI, write it from a secret before the build.

### The archive for App Store Connect

`flui build ios --ipa` also writes `<name>.ipa` beside the `.app`: the signed bundle under
`Payload/`, as Xcode exports it, with no Xcode project. A bundle for a device states the SDK and
the Xcode that made it, which App Store Connect checks, and carries the icon `[app] icon` names in
an asset catalog `actool` compiles. App Store Connect refuses an archive without an icon, so name
one: a PNG of 1024x1024 pixels with no alpha channel, checked before the compile.

The App Store takes a bundle signed with a distribution certificate and an App Store profile. With
any other signature, or none, the archive is still written and the build says that no store takes
it. `--ipa` is refused with `--lib` and `--simulator`, which build nothing a device runs.

### Uploading to App Store Connect

```bash
flui upload ios                    # the .ipa the last `flui build ios --ipa` left
flui upload ios dist/Notes.ipa     # or this one
flui upload ios --no-wait          # return once it is sent
```

The upload speaks the App Store Connect API itself, with the key `[app_store]` names, so it runs on
any host: build on a Mac, upload from a Linux job. The application must exist in the account; its
bundle identifier and the build's numbers are read from the archive. What App Store Connect refuses
of every archive (no signature, no profile, no icon, a Simulator build) is refused before a byte is
sent. A part of the archive the network loses is sent again.

Then the command waits up to an hour for App Store Connect to read the build and prints its
warnings, or fails with its reasons. A build it takes is ready for TestFlight; submitting a version
for review stays on the App Store Connect site.

### Packages for Linux

`flui build linux --appimage` writes `<name>-<arch>.AppImage`, a file a user makes executable and
starts, and `--flatpak` writes `<id>.flatpak`, which `flatpak install` takes. Both hold the
executable, its assets, the desktop entry and the icon, so `flui.toml` names `[app] id` and
`[app] icon`; Flatpak also asks for an id of three labels or more. What is missing, a permission
`flatpak` does not know and a link or a directory where a package goes are refused before the
compile. A format that cannot be made leaves the packages of an earlier build as they are.

- An AppImage is made by [`appimagetool`](https://github.com/AppImage/appimagetool), which runs the
  host's `file` command and downloads the newest runtime an AppImage starts with;
  `FLUI_APPIMAGE_RUNTIME` names a file to use instead, so that a CI build stays the same. The
  package carries no libraries. It takes those of the window system,
  `libxkbcommon` and the graphics driver from the system that starts it, whose glibc has to be as new
  as the build machine's, so build on the oldest distribution the application supports.
- A Flatpak is made by `flatpak` itself, without a manifest or `flatpak-builder`, and runs on
  `org.freedesktop.Platform` 26.08, which `flatpak install` fetches from Flathub. It holds the
  executable this machine compiled, so a build machine with a glibc newer than that runtime's makes a
  Flatpak that installs and does not start. The sandbox gives the application its window, on Wayland
  or X11, and the GPU. Everything else is asked for by name.

`[linux] categories` takes the
[registered categories](https://specifications.freedesktop.org/menu/latest/) an application may
name, a main one among them, and your own as `X-Name`. One that `desktop-file-validate` 0.27 does
not know yet is refused, since `appimagetool` checks the entry with it:

```toml
[linux]
categories = ["Office"]                          # the menu sections; `Utility` without it
flatpak_permissions = ["--share=network"]        # as `flatpak build-finish` takes them
```

Flathub builds its packages from a manifest of its own and asks for AppStream metadata, which
`flui build` does not write.

### A build that learns from the tests

`flui build desktop --release --pgo` builds the application's tests first, counting which way the code
goes, runs them, and then builds the application with the compiler optimizing for that way: what runs
often is inlined and laid out together, in FLUI's own code as in yours (profile-guided optimization).
How much it gives and on what is in
[`ARCHITECTURE.md`](ARCHITECTURE.md#a-build-learns-from-the-tests).

- It needs the toolchain's own LLVM tools: `rustup component add llvm-tools`. `LLVM_PROFDATA` names
  another `llvm-profdata`.
- The tests are those of the package that is built, documentation examples left out. The best teacher
  is a test that opens the screens and uses them; a flow no test comes near is built as it is
  without `--pgo`, not worse. A test that fails stops the build, and so does a package without tests.
- It takes about twice as long as `--release` alone, since everything is compiled twice, FLUI
  included. Both builds are in `flui-pgo` in cargo's directory, and an ordinary build stays as it was.
- It is for the desktops, on a machine of the target, because the tests run there. It goes with the
  packages (`--msix`, `--appimage`, `--flatpak`, `--notarize`) and not with `--universal`.
- A profile with `panic = "abort"` learns less: tests are always built to unwind, and a function that
  cleans up on the way is another function there.
- `--json` tells `build.phase` with the name `train`, then the events of `flui test`.

## Checking the environment

```bash
flui doctor
flui doctor --android --fix    # missing Android rustup targets are installed
flui doctor --json
```

Required checks (Rust at or above the CLI's MSRV, host target, Cargo, rustup,
Git) make the command exit 3 when they fail. Android, iOS and Web toolchains
only warn unless you select them explicitly with `--android`, `--ios` or
`--web`. Every external probe has a 10-second deadline; a hung tool is
reported, never waited on. Java's macOS stub (which prints "Unable to locate a
Java Runtime") is detected as missing, not as installed.

Inside a FLUI project a Project section follows. `project.declarations` reads
what the crates the app links declare for its manifests
(`[package.metadata.flui.declares]`, ADR-0307) and fails on a malformed table,
as `flui build` would. `project.android-manifest` fails when
`<project>/platforms/android/app/src/main/AndroidManifest.xml` was not written by
`flui build`, listing what it lacks. `project.windows-identity`, for a project whose
`target_platforms` name `windows` (in any case), read before the rest of `flui.toml` loads, checks
the package's identity and signing key as a release `flui build windows --msix` resolves them (not
the packager, the logos or the assets) and fails with the text the build prints for each it
refuses; it warns when no `[signing.windows] publisher` is named, since the MSIX package would be
a test package, when the certificate's password is not set, and on a host other than Windows when
a key is named, which a Windows job then signs with. A Windows project's `flui.toml` that does not
load fails it; a project that does not target Windows gets no such check.
`--manifest PATH`, repeatable, checks a
manifest FLUI does not write, such as an embedding project's
`AndroidManifest.xml` or `PrivacyInfo.xcprivacy` (XML form), against the
crates of the project in the current directory: one `project.manifest` check
per path, failing with each missing entry, the crates that declare it and the
lines to add. An Android file that is not Gradle's merged manifest carries a
`note` saying entries merged in from libraries are not seen.

```bash
flui doctor --json --manifest ../host/app/src/main/AndroidManifest.xml
```

`--domains` fetches, for each associated domain the crates declare, the file
an Apple platform (`/.well-known/apple-app-site-association`) and the one
Android (`/.well-known/assetlinks.json`) read to verify the application's
`https` links, over the built-in HTTP client and without following a redirect, as the platforms
do: one `project.apple-app-site-association` and one `project.assetlinks`
check per domain, the address in the event's `url`. It is the only network
`flui doctor` touches, so it runs only when asked. The domains are those of
the application `flui build` compiles, read with `cargo metadata` and `cargo
tree` as the build reads them (which writes `Cargo.lock` when the project has
none): `--package` and `--example` name the member as they do for `flui
build`. Without them, in a workspace where no one binary is selectable, every
member's domains are checked, joined, under a `project.domains` warning.

The Apple file must name the application under the App ID prefix `flui build`
signs it with. On a Mac, with `ios_profile` (else `macos_profile`) named in
`[signing.apple]`, that is the profile's prefix, read, decoded and checked as
`flui build --dry-run` does. Elsewhere, or when that plan is refused, it is
taken to be `[signing.apple] team`, and each Apple check, passing or failing,
carries a note saying so; without a team the note says the team was not
compared. The Android certificate fingerprints are not compared with the
signing key.

## Devices and emulators

```bash
flui devices
flui devices --platform ios --details
flui emulators list
flui emulators launch "iPhone 17 Pro"       # exact name, id, or unique prefix
```

Discovery never fails the command: a missing `adb` or Xcode is reported as a
problem row with a hint. On macOS and Windows browser versions are read from
the installed bundle, never by launching the browser; on Linux a bounded
`--version` probe is used.

`flui run --device` accepts any id or name from this list, or a unique
prefix: this machine, iOS simulators, installed browsers, and Android
devices or emulators that `adb` reports online (an unauthorized or offline
one is refused with exit code 5 and the reason).

## Machine-readable output

`--json` turns every command into an NDJSON stream on stdout. Each line is an
object with an `event` field; human text, if any, goes to stderr.

| Event | Emitted by |
|-------|------------|
| `doctor.check`, `doctor.fix`, `doctor.summary` | `doctor` |
| `device`, `devices.summary` | `devices` |
| `emulator`, `emulators.summary`, `emulator.launch` | `emulators` |
| `create.start`, `create.file`, `create.done` | `create` (also with `--dry-run`) |
| `run.start`, `run.build.start`, `run.build.done`, `run.dylib {exports}` (on Windows, the symbols the development dylib of an image session exports), `run.image {cargo}` (an image an image session built, `false` when its recorded compile built it without cargo), `run.app.start`, `run.app.log`, `run.app.exit`, `run.explore.build.start`, `run.explore.build.done` (the build an agent's `app_explore` or `app_check` uses), `run.watch {paths}`, `run.change`, `run.reload {outcome, elapsed_ms, reason}` (the report `app_reload` answers with: `{"applied": {"tier": …, "behind"?: {"named": […], "omitted": n}, "kept"?: [{"file", "body"}]}}`, `"unchanged"` or `{"failed": {"diagnostics": […], "omitted": n}}`), `run.app.stop`, `run.stop` | `run` |
| `run.web.serve {url, dir}`, `run.web.open {browser, url, agent?}` | `run --device browser:…` |
| `run.agent.ready {endpoint, session, forwarded?, relayed?, run?}`, `run.agent.taken {session}` | `run --agent` (`taken` where `flui mcp` asked for a run and another serves the project; `forwarded` on Android, `relayed` in a browser, `run` where it serves reloads) |
| `build.start`, `build.phase`, `build.done` | `build` |
| `build.plan` | `build ios --dry-run` and `build macos --dry-run`: the signing plan, between `build.start` and a `build.done` with `"dry_run": true` |
| `test.start {captures, every_step}`, `test.plan {tests, at_once}` (the programs are built; documentation examples are not among `tests`), `test.case {package?, target, executable?, name, outcome, reason?, duration_ms?, attempts?, unverified?}` (a test that ended: `"passed"`, `"failed"`, `"timed_out"` or `"ignored"`, with the reason its attribute gives; `attempts` when it ran more than once; `unverified` the goldens it holds that this machine could not verify; a documentation example and a test for another machine have no `package` and no `duration_ms`), `test.failure {package?, target, executable?, name, output, truncated}` (what a failed test printed, its last 64 KiB), `test.done {ok, exit_code?, overtaken?, duration_ms, targets, passed, failed, ignored, filtered_out, failed_before?}` (`targets` is 0 when the tests did not build, or a save reached none; in a watch there is no `exit_code`, `overtaken` says that a save or a key ended the run, and `failed_before` counts the tests that still fail out of a save's reach), `test.waiting {changes, review}` (how many changes of references wait, and the command that shows them), `test.candidate {id, kind, reference, is_new, candidate, difference?, summary, held_by, trouble?}` (`--review`: one of them, with the files of what would be taken and of what differs, the tests that hold it in `held_by`, `[{test, secs_ago}]`, and why it cannot be taken as things are), `test.page {file}` (`--review`: a page was written there), `test.unreadable {slot, reason}` (`--review`: a directory of the store that cannot be read as a change, and why), `test.coverage {report, lines, ran, files}` (`--coverage`: how many lines hold code and how many of them ran, and as much of each of `files`, `{file, lines, ran, missed}`, where `missed` is the first and the last line of each stretch that did not), `test.watch {packages}` (a `--watch` waits for a save), `test.change {files}` (a save starts a run), `test.written {files}` (a change of these started none: they are taken for files the tests write) | `test` |
| `analyze.skill`, `analyze.skill_not_copied`, `analyze.done`, `format.done` | `analyze`, `format` |
| `skills.copied`, `skills.removed`, `skills.refused`, `skills.done` | `skills sync` |
| `drive.answer {method, result, file?}` (`file`: where a screenshot, or the picture of a changed reference, went), `drive.error {method, error}` (the protocol's error object: `code`, `message`, `retry`, …) | `drive` |
| `clean.removed`, `clean.done` | `clean` |
| `upgrade.check`, `upgrade.check_dependencies` | `upgrade --check` (crates.io) / `--check --dependencies` (`cargo update --dry-run`) |
| `platform.added`, `platform.removed`, `platform.list` | `platform` |
| `completions` | `completions` (the script travels inside the event) |
| `error` | any command that fails (`message`, `code`) |

Under `--json` a compiler's diagnostics go to standard error, and so does what a test prints under
`flui test -- --nocapture`.

In `--json` mode `flui run` pipes both of the app's output streams and
forwards each line as `run.app.log {stream: "stdout"|"stderr", line}` (a line
over 64 KiB arrives as several events, cut after a whole character), so a
tool driving the dev loop sees the build, the app and everything it prints
on one stream. `run.stop {interrupted}` closes every `run.start`; a failure
or Ctrl-C then adds the final `error {code}` event.

```bash
flui devices --json | jq -r 'select(.event=="device" and .platform=="ios") | .id'
```

## Exit codes

| Code | Meaning |
|-----:|---------|
| 0 | Success (also: a prompt cancelled on purpose, and `flui mcp` or `flui drive session start` told to end) |
| 1 | Generic failure; for `flui drive`, a call the app refused, a check that does not hold, or a changed reference that was not taken or refused; for `flui test --review`, changes that wait where nobody is asked, or a slot of the store that cannot be read |
| 2 | Usage error (unknown flag, conflicting selectors) or an unsupported target |
| 3 | Environment: a required tool, Rust target, Android SDK part or environment variable is missing, or `doctor` found errors |
| 4 | The project's build, tests, lints or format check failed |
| 5 | The requested device or emulator does not exist |
| 6 | Not a FLUI project (wrong directory, or a library crate given to `run`) |
| 7 | A prompt was needed but the session is non-interactive |
| 130 | Interrupted with Ctrl-C, or with `SIGTERM` on Unix or a closed terminal on Linux while `run`, `record` or `test` works or `drive` makes a call |

## Configuration (`flui.toml`)

```toml
[app]
name = "my_app"            # letters, digits, `-` and `_`; checked when the file loads
display_name = "My App"    # optional: the name the application is shown by
version = "0.1.0"
build = 12                 # optional: the store build number (versionCode, CFBundleVersion)
id = "com.example.my_app"
icon = "assets/icon.png"   # optional: a 1024x1024 opaque PNG; iOS, Android, web and Linux builds carry it
languages = ["en-US", "ar"] # optional: the languages it speaks, the one to fall back to first
orientation = "portrait"   # optional: or "landscape"; a phone's way up, an iPad turns all the same
launch_color = "#0b1220"   # optional: the colour until the first frame; or { light = "#faf7f2", dark = "#0b1220" }

[build]
target_platforms = ["macos", "ios", "web"]

# Optional: the lowest release the app runs on, above FLUI's floor.
[platforms.ios]
min = "16.4"

[platforms.android]
min = 26

# Optional: the web page. `base_href` is the path the build is served from;
# `page` would name the project's own page template.
[web]
base_href = "/apps/demo/"
description = "A FLUI application."
theme_color = "#1a73e8"

# Optional: who publishes the MSIX package (`flui build windows --msix`) and
# the key that signs it: a `.pfx` file, its password in
# FLUI_WINDOWS_CERTIFICATE_PASSWORD, or `thumbprint`, a certificate in the
# user's store; `timestamp_url` keeps the signature valid past its expiry.
[signing.windows]
publisher = "CN=Example Corp, O=Example Corp, C=US"
certificate = "keys/example.pfx"
timestamp_url = "http://timestamp.digicert.com"
```

`[app].id` is the application's one identifier; `flui create` makes it from
`--org` and the name (`-` becomes `_`). Every platform name comes from it:
it is the Android package as written, the Apple bundle identifier with `_` as
`-` (`com.example.my-app`), and it names the application's data directory.
`flui create` writes it into the project's `.cargo/config.toml` as
`[env] FLUI_APP_ID`, so every cargo invocation builds the application with it, and
beside it the name as `FLUI_APP_NAME`, which titles a window the application gives
no title (on the Web, the tab),
and `flui build` and `flui run` rewrite those keys and the one of the languages
(below) to what `flui.toml` says, leaving the rest of the file alone: as they
start, and while `flui run` runs with each build of the whole application (`R`
on a desktop, any build on Android; in a browser, start the run again). A
`flui.toml` that still names `organization` is refused with the `id` line to
write instead.

`[app].languages` lists the languages the application is translated into. The
package states them (Android's `localeConfig`, an Apple bundle's
`CFBundleLocalizations` and `.lproj` directories, the MSIX manifest's
`Resource`s, the web page's `lang`), so Android 13 and later, iOS and macOS let
the user pick a language for this application alone, and a store lists them; a
Linux package states none. The application is compiled with them on every system
(`[env] FLUI_APP_LANGUAGES`, kept in line as the identifier is, and removed when
`flui.toml` lists none): they are the `supported_locales` of a `WidgetsApp`,
`MaterialApp` or `CupertinoApp` that names none of its own, under its tests as
well. A tag is a language,
then a script, then a region (`en`, `pt-BR`, `zh-Hant`, `zh-Hant-HK`).

`[platforms.<environment>] min` raises FLUI's floor ([version map](../../docs/version-map.md))
for `windows` (a build number), `macos` and `ios` (a release in quotes) and
`android` (an API level); a value below FLUI's, or any `min` for `web` or
`linux`, fails the build. `flui build` writes the higher of the two into the
APK, the `Info.plist`, the deployment target rustc links with and the MSIX
manifest (at least 17763, the first Windows that installs a package by itself),
and the app refuses to start below it. A plain `cargo build` uses FLUI's floor alone.

`flui build web` writes the page (`index.html`) on every build, and puts the
code it loads (`app.js`, `app_bg.wasm`, `flui.js`, `flui.css`) under
`pkg/<hash>/`, named by the hash of its content, and removes the bundles of
earlier builds once the new page is written. A server may cache a bundle for
good (`Cache-Control: public, max-age=31536000, immutable`); the page, the
manifest, the icons and the assets keep their names and are revalidated. The
page has no inline script or style, so it runs under
`script-src 'self'; style-src 'self'`; it names `[web] base_href` as its
`<base href>` (the site's root when absent: an absolute path of plain
segments, starting and ending with `/`), asks for `viewport-fit=cover` so the
app reads the safe area and for `<meta name="text-scale" content="scale">` so its
text follows the system's text size (a page of your own needs both tags for the
same), and states `[web] description` and
`[web] theme_color`. The build makes the icons of the tab, of an iPhone's home
screen and of an installed page from `[app] icon`, and the manifest from
`flui.toml`. A `manifest.json` and an `icons` directory the project keeps in its
web platform directory are used instead, a manifest that names no icons given
the ones made.

The page is light or dark as the device is until the first frame, shows that it
loads after half a second, and says so when the application cannot start: a file
that did not arrive, a browser with neither WebGPU nor WebGL 2, an application that
ended before it drew. Its own
scripts hear the same on `window`: `flui-first-frame`, and `flui-start-failed`,
whose `event.detail.reason` is `load`, `browser` or `crash` and which
`event.preventDefault()` takes over. A template with content of its own shows that
while it loads, in place of the indicator, and takes it away at
`flui-first-frame`.

A project that kept the page earlier versions scaffolded must choose: the
build stops while that `index.html` exists, until it is deleted or named as
the page template with `page` under `[web]`. A template holds
`{{flui_module}}` where the app starts (outside a comment: the build checks
only that it is there) and may hold `{{flui_base}}`, `{{flui_manifest}}`,
`{{flui_icons}}`,
`{{flui_stylesheet}}`, `{{flui_title}}`, `{{flui_description}}` and
`{{flui_theme_color}}`, the last three escaped for HTML text and for
attribute values in quotes only: put them nowhere else (not in a script, a
style or an unquoted attribute). `theme_color` is a hex colour or a CSS
colour name. Paths under `[web]` are relative to `flui.toml`.

`flui run` serves its build under the same base path, and answers a browser
navigating to a path that is no file (a deep link into the app's routes) with
the page; a missing asset, a request that is not a navigation and any path
outside the build directory get a 404.

An unknown top-level table is ignored, and so is an unknown key of `[app]`, `[build]`, `[signing]` and
`[web]`; the other tables refuse a key they do not know, and `[platforms]` an environment, so a
misspelt one is told. There is no global configuration file
and no telemetry setting, because the CLI stores nothing about you and sends
nothing anywhere.

## Coming from Flutter

| Flutter | FLUI |
|---------|------|
| `flutter create app` | `flui create app` |
| `flutter run` + `r` / `R` / `q` | `flui run` + `r` / `R` / `q` |
| `flutter run -d chrome --web-port 8080` | `flui run --device browser:chrome --web-port 8080` |
| `flutter run -d emulator-5554` | `flui run --device emulator-5554` |
| `flutter devices --machine` | `flui devices --json` |
| `flutter emulators --launch x` | `flui emulators launch x` |
| `flutter doctor -v` | `flui doctor -v` (plus `--json` and `--fix`) |
| `flutter build macos` / `apk` / `web` | `flui build macos` / `android` / `web` |
| `flutter analyze` / `flutter test` | `flui analyze` / `flui test` |
| `flutter --suppress-analytics` | not needed; there are none |
| `flutter logs` | app stdout in the terminal, or `run.app.log` events with `--json` |

## Shell completions

```bash
flui completions bash > ~/.local/share/bash-completion/completions/flui
flui completions zsh  > ~/.zfunc/_flui
flui completions fish > ~/.config/fish/completions/flui.fish
flui completions powershell >> $PROFILE
```

The script is the only thing written to stdout; installation notes go to
stderr and are silenced by `--quiet`. With `--json` the script is delivered
inside a `completions` event instead.

## Contributing

Bug reports and pull requests are welcome at
[github.com/vanyastaff/flui](https://github.com/vanyastaff/flui/issues).
The CLI lives in `crates/flui-cli`; before opening a pull request, run:

```bash
cargo fmt -p flui-cli
cargo clippy -p flui-cli --all-targets -- -D warnings
cargo nextest run -p flui-cli
```

The integration tests drive the built `flui` binary, so every command has
both a human-mode and a `--json` assertion; a change to output or exit codes
belongs in the tables above and in the [changelog](https://github.com/vanyastaff/flui/blob/main/CHANGELOG.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE](LICENSE) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.

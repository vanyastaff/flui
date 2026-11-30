### Added

- **`flui-cli`**, **`flui-protocol`**: a reassemble of `flui run` names the bodies the edit
  changed that state the app keeps runs as they were until a restart (ADR-0394 §4): a
  `create_state`, an `init_state` or the `#[flui::main]` entry, which a reassemble does not run
  again, and each function the closures they write, or a closure a method stores in a field of
  `self`, reach by name through the library. It warns with the restart that applies them, and
  protocol 0.39 answers them as `kept` in `Reloaded::Applied` (`KeptBody`, at most
  `MAX_KEPT_BODIES`).

- **`flui-view`**: `flui_view::reload` (under `cfg(flui_dev_reload)`, which `flui run` passes to a
  development build, or with the `testing` feature) moves an element an earlier image of the
  application built behind the vtable of the image now loaded: `adopt::<E>` hands back
  `Adoption::Adopted` with the same allocation, `NotThis` for another type, and `Refused` for one
  of `E`'s `TypeId` whose size or alignment differs. `View::adopt_element` defaults to `NotThis`;
  `#[derive(StatelessView)]`, `#[derive(StatefulView)]` and every `impl_*_view!` macro write it
  as `adopt` of the element they mount (ADR-0394 §2).
  Under the same cfg each derive and macro of a concrete view type also writes an entry in its
  image's adopter table, a link section that `dev_reload::AdopterTable` reads by `type_name`, so
  a loader can adopt an element by its type; a name two entries state refuses its elements, and a
  generic type writes none (ADR-0394 §2).
- **`flui-hot-reload`**: `ImageReloadHook` (feature `host-hook`) loads the images of an
  application's code that a `BuildManifest` names (ADR-0394 §1): it maps each one, keeps it mapped
  until the process exits, runs the entry of the last one at a restart and lends a UI runtime's
  build owner the image of its version, which tells its code from an earlier image's by the
  address ranges the platform mapped, on Linux, macOS and Windows; on another host an image is
  refused with `LoadError::Unmapped`, which the hook logs.
- **`flui-app`**, **`flui-macros`**: under `cfg(flui_dev_reload)` (or `flui-app`'s `testing`
  feature), on Linux, macOS and Windows, `#[flui::main]` writes the two symbols
  `ImageReloadHook` resolves in an application's image: `flui_image_entry`, which runs the
  function inside a restart's hand-over and nothing without one, and `flui_image_adopters`, the
  image's adopter table (`flui_app::__entry::image_exports!`, ADR-0394 §1). A build with neither
  writes nothing. Under them, a crate that forbids `unsafe_code` refuses the attribute's
  `#[allow(unsafe_code)]`, as it refuses a view derive's.
- **`flui-app`**: `flui_app::__entry::launch(hook)`, under the same cfg, is the `main` of a
  development launcher (ADR-0394 §1): it runs the first image's entry through the hand-over a
  restart opens and runs the application it hands over with `hook` as its reload hook. An entry
  that hands nothing over is the new `LaunchError::NoApplication`. `flui_app::testing::HeadlessRun::launch`
  does the same on the headless platform. **`flui-hot-reload`**: `ImageReloadHook::run_entry`
  called before the hook is attached maps the image its manifest names first.

- **`flui-cli`**: `flui run` warns once for each `static` item, and each `static` a
  `thread_local!` or `lazy_static!` declares, in the worker crate of a hot-reload project: each
  reload starts it over (ADR-0394 §5).

- **`flui-cli`**: `flui create` writes a `rust-analyzer.toml` that gives rust-analyzer its own
  target directory (`target/rust-analyzer`), in every editor. Its check on each save no longer
  holds the lock on `target/` that `flui run`'s rebuild of the same save waits on: with the
  check running beside it, five one-line edits of the counter rebuilt in a median 1.64 s
  (1.61–1.72 s) instead of 1.94 s (1.61–2.10 s); with no check, 1.49 s.

- **`flui-cli`**: a debug `flui run` of a desktop application, or of a worker project's host,
  shows each rebuild over the app's windows: a chip while it builds, and a panel of the compiler's errors
  with their `file:line:column` while the last build failed. The banner takes no input, and every
  compiler message still reaches the terminal as cargo writes it. `--no-build-overlay` turns it
  off (ADR-0395).
- **`flui-protocol`**: protocol 0.29 adds `build.report` and the method effect `annotates`, which
  an observer may call: it changes only what the development tools draw over a window, never the
  app. `MethodEffect::changes_app` is the one rule for what an observer may call and what a
  timed-out call may resend. A failed build's `Diagnostics` keeps at most `MAX_DIAGNOSTICS` and
  counts the rest, and a report with more is refused while it is decoded; protocol 0.30 states
  that bound in the schema.

- **`flui-cli`**: `flui run --json` reports `run.watch {paths}` once the sources are watched; a
  save made after it is a change the run sees.

- **`flui-cli`**: `flui mcp` gains `flui_reload`, which rebuilds the app and applies the build
  through the `flui run --agent` that started it, and answers what the reload came to: applied
  at a tier, or failed with the compiler's errors and their `file:line:column`, with the time it
  took. A `flui run --agent` that rebuilds on saves (hot reload, not `--release`) serves it at a
  private run endpoint of its own, names it `run` in `target/flui-agent.json` and reports it in
  `run.agent.ready` (ADR-0401).
- **`flui-protocol`**: protocol 0.31 adds `run.reload { at_least? }`, served by the new
  `ServedBy::Supervisor`, with `ReloadTier`, `ReloadParams`, `ReloadReport` and `Reloaded`.
  `ClientRole::may_call`, `launch::same_token` and `ServerLine::malformed` (with
  `envelope::Unread`) hold, for every server of the protocol, which
  calls a role may make, how a hello's token is compared and how a line that is not a request
  is refused.
- **`flui-app`**: on the desktop, `Application::run` and `run_resident` called while a
  development restart runs the application's entry hand the application to that restart and
  return `Ok(())` without starting a loop (ADR-0393 §4). Window options no window can be asked
  for fail there as at a start, and a second `run` in the same entry returns the new
  `LaunchError::AlreadyHandedOver`.
- **`flui-app`**: the desktop loop restarts the application in the process when the hook reports
  a version of another layout (ADR-0393 §4): it disposes every `State`, closes the windows the
  application opened without asking them, stops its services and drops what it built, runs the
  entry again and composes the application it hands over into the main window it kept, then
  reports `ReloadOutcome::Restarted`, or `RestartFailed` with the reason. A loop with no window
  polls the hook on its wake. Files the system opens after a restart reach the later
  application's `on_open_files`. `flui_app::testing::ScriptedReload` is a hook a test drives:
  it reports the versions the test loads, runs the entry the test gives it and keeps what the
  loop reported (`ScriptedOutcome`, `RestartReason`).
- **`flui-view`**: `ReloadOutcome::Restarted` carries `Unapplied`, what the later application
  configured that the restart left as the process started it: its executors, which a process
  restart applies.

- **`flui-painting`**: `HostFontFeed::cache` returns the `HostFaceCache` the feed keeps what it
  delivered in, and `HostFaceCache::collection` builds a fresh collection from it with no second
  scan of the host, with the `FallbackOrder` that writes it. One built before the feed lands is
  the collection the feed feeds.

- **`flui-protocol`**: protocol 0.35 adds `ReloadReason` and `ReloadReport::reason`, why the tool
  applied a reload at its tier (ADR-0393 §5): only function bodies changed, the shape of an item
  changed, a source was added or removed, a file the tool does not place by its shape, a
  dependency, an edit of a project whose every edit replaces its process or of no Rust source, a
  worker edit no running host was there to reload, or a request. A reason a newer schema adds
  reads as `Unknown`.
- **`flui-cli`**: `flui run` prints each reload's outcome, reason and time from the save
  (`Reassembled in 0.9s: only function bodies changed (logic/src/lib.rs)`), and `run.reload` and
  `flui_reload` answer the reason, a file named relative to the directory the run runs in.
- **`flui-protocol`**, **`flui-view`**, **`flui-runtime`**, **`flui-app`**: protocol 0.36 adds the
  `reload` event, `{"version": {"layout", "revision"}, "outcome": {"kind": …}}`, what the app's
  process did with each version of the code (ADR-0393 §5): `reassembled` once per UI runtime,
  `restarted` with the settings it left `unapplied`, or `restart_failed` with its reason
  (`ReloadEvent`, `CodeVersion`, `ProcessOutcome`, `UnappliedSetting`, `RestartFailureKind`; an
  outcome a newer schema adds reads as `Unknown`). It names no window: a subscription to `reload`
  that names none receives each one reported after it subscribed, with a `gap` when it fell
  behind, and a filter naming a window selects none. The desktop and iOS loops report each
  outcome to their development agents through the new `DevAgentHook::code_reloaded` after the
  reload hook's `applied` (`DevAgentHost::code_reloaded`), and the driver agent streams it
  (`agent::Service::code_reloaded`). An app speaking 0.36 refuses older clients.

- **`flui-cli`**: a worker project's `flui run` waits up to 10 s for the running host to report
  what it did with each worker build (the agent's `reload` event, ADR-0393 §5). A build the host
  did not load in that time, a restart that failed or one that left a setting unapplied restarts
  the host, and the run says why; the host's agent session is opened with `--no-build-overlay`
  too.

### Changed

- **`flui-protocol`**, **`flui-app`**, **`flui-cli`**: protocol 0.38 adds `behind` to the
  `reassembled` outcome of the `reload` event and to `Reloaded::Applied`. It lists the view types
  whose elements a reassemble left on an earlier build's code when its frame ended
  (`ViewsBehind`). At most `MAX_VIEWS_BEHIND` are named, the rest are counted, and a longer list
  is refused while it is decoded. The app sends them. `flui run` prints them with the restart
  that brings them onto the build, and answers them in `run.reload` and `flui_reload`
  (ADR-0394 §4). The wire stays additive, but `ProcessOutcome::Reassembled` is now a
  `#[non_exhaustive]` struct variant, built with `ProcessOutcome::reassembled(behind)`.

- **`flui-cli`**: on Linux, `flui run` of a desktop application whose library holds its
  `#[flui::main]` function reloads the library as images in one process (ADR-0394 §1): it builds
  the development dylib and the launcher once, then an image of the library for each edit, which
  it stages and names in the image manifest with its version. A body edit reassembles the running
  application, a shape edit restarts it in the process, and an edit to a manifest, the lock file
  or a crate outside the library replaces the process, as the edit after the 200th image does. A
  client's `run.reload {at_least: "restart"}` restarts it in the process. A library without the
  entry, and macOS and Windows, go on by process restart.

- **`flui-view`**, **`flui-rendering`**: the adopt of a render view's element (`impl_render_view!`,
  `impl_stateful_render_view!`) moves its render object behind the adopting image's vtable too,
  through the new `PipelineOwner::rebox_render_object`, and marks it for layout; an adopt whose
  render object changed its size or alignment moves neither and is refused
  (`PipelineOwner::can_rebox_render_object`, ADR-0394 §2). The adopt of a parent-data view's
  element moves the parent data box it wrote on each render child the same way
  (`PipelineOwner::rebox_parent_data`) and marks the render parent for layout.

- **`flui-view`**: the build owner keeps the `ImageCode` a reassemble to a version was lent until
  the next one, and adopts into it each element an update or a `GlobalKey` retake finds behind,
  by the new view when that view is the image's (`View::code_address`) and else by its type, and
  each element a mount finds behind, by its type. An element whose adopt is refused is not
  updated, so it keeps running the code its memory matches until the restart.
  `BuildOwner::reassemble`, `WidgetsBinding::perform_reassemble` and
  `UiRuntime::perform_reassemble_entered` take the image as the new
  `dev_reload::ReassembleImage`: `Lent` with the image of the version, `Without` for a version
  the hook lent none for (the owner then keeps none), or `Kept` for a rebuild without a version.
  `BuildOwner::take_adoptions`, `WidgetsBinding::take_adoptions` and
  `UiRuntime::take_adoptions_entered` drain what the tree found since the reassemble, and
  `WidgetsBinding::keep_image_of` gives a presentation installed later the image the others keep.
  **`flui-app`**: a refusal found after the loop's reassemble raises to a restart at the next
  frame boundary (ADR-0394 §2).

- **`flui-view`**: `ReloadOutcome::Reassembled` names the view types still behind (`behind`), and
  `ReloadOutcome::Restarted` why a reassemble raised to it (`raised: Option<RaiseReason>`, new
  `dev_reload::RaiseReason::ElementRefused`); `ReloadOutcome::reassembled` and
  `ReloadOutcome::restarted` take each. **`flui-app`**: a reassemble whose adopt is refused
  restarts the application on the desktop in the owner turn after its frame, to the newest
  version loaded then (ADR-0394 §2).

- **`flui-view`**: `DevReloadHook::image_code` lends the code of the image a version was built as
  (`dev_reload::ImageCode`, with `CodeAddress` and `Adopter`), and a reassemble adopts into it
  each element an earlier image built, by its view type, before it marks the tree:
  `WidgetsBinding::perform_reassemble`, `BuildOwner::reassemble` and
  `UiRuntime::perform_reassemble_entered` now take that image and
  return the view types left behind (`Adoptions`), which the hot-reload loop logs (ADR-0394 §2).

- **`flui-cli`**: a project `flui create` writes declares no `cdylib`: the library is an rlib, and
  `flui build android` and `flui run` on an Android device compile it as the `cdylib`
  `NativeActivity` loads with `cargo ndk rustc -p <package> --lib --crate-type cdylib`. A desktop
  debug build no longer links a second copy of the framework into a shared library on every
  edit, which took 0.6–0.8 s of the 2.1 s from a one-line edit to a built counter. A project that
  still declares the `cdylib` builds the same library; one whose workspace's default members are
  several packages now builds the library of the package in the project's directory.
- **`flui-cli`**: `flui run` reports a save after 80 ms of quiet, instead of 500 ms on the
  desktop and 300 ms for an Android scene plugin, and the saves reported while a rebuild runs are
  one rebuild after it, not one each.
- **`flui-hot-reload`**: a host reads its worker or scene artifact every 50 ms instead of every
  500 ms (`timing::ARTIFACT_POLL`, `timing::WATCHER_POLL`), so a rebuilt worker is picked up up
  to half a second sooner. An artifact that failed to load is opened again once it changes, or
  after a second, not on every read.
- **`flui-cli`**: in `flui run` of a desktop application, a save, `r` and `R` rebuild while the
  application keeps running and replace it only with a build that succeeded, on every desktop. A
  compile error leaves the previous build on screen instead of closing the window for the length
  of the build. The application runs from a copy of its executable staged under
  `target/<profile>/flui-run/`, named by its content (a hard link on Linux and macOS), so a build
  never writes the file it runs, which Windows refuses (ADR-0393 §2); the build overlay now shows
  on Windows too.
- **`flui-cli`**: `flui run --json`'s `run.reload` event is the report `flui_reload` answers
  with, `{"outcome": {"applied": {"tier": …}} | "unchanged" | {"failed": {"diagnostics": […], "omitted": n}},
  "elapsed_ms": …, "reason": {"kind": …}}`, for every reload whatever started it, in place of
  `{"kind": …, "ok": …}`.
- **`flui-cli`**: `flui run` of a desktop application starts the executable its build wrote, with
  the library path `cargo run` sets (not its `CARGO_*` variables, `[env]` or runner), instead of
  running `cargo run`, which checked the sources again and could start a build nobody reported.
  A rebuild of the content the app already runs leaves the app running, so a save and a
  `flui_reload` of the same edit restart it once, and an edit that builds the same bytes (on
  Linux, one to a comment alone) leaves it running. The reload's outcome
  is `"unchanged"` (protocol 0.34, which refuses older clients), and the `r` key
  reads "Rebuild, and restart if it changed".
- **`flui-view`**: a development reload hook reports the version of the code it loaded,
  `ReloadEvent::Loaded(CodeVersion)` with a `LayoutEpoch` and a `Revision`, in place of
  `ReloadEvent::Patched` (ADR-0393 §3). `DevReloadHook` gains `applied`, which the host calls
  with a `ReloadOutcome` once per UI runtime that reassembled and once per restart,
  `reassemble_requested` for the loaded code's own rebuild request, and `run_entry`. The loop
  keeps one record of versions: a version is applied once to each UI runtime, an idle window
  reassembles to the latest one, and a version reported twice changes nothing.
- **`flui-cli`**, **`flui-hot-reload`**: `flui run` writes the worker's `.flui_worker_plugin`
  manifest as JSON, `{"path", "layout", "revision"}`, with a new revision for each staged build
  (`flui_hot_reload::BuildManifest`, which an image's manifest is too). A worker loaded without a manifest has no version and is
  not reassembled, and `WorkerReloadDriver::loaded_version` reads the version of the loaded image.
- **`flui-cli`**: `flui run` of a host/worker project places each edit by the shape of the worker
  crate (ADR-0393 §2): an edit to function bodies alone reloads the worker in the running host,
  and one that changes an item outside them (a field, a signature, the body of a `const fn` or
  an `async fn`, an item declared in a body) replaces the host process, as an edit to the types
  crate does. That edit used to reload the worker, with nothing guarding the elements an older
  worker had built. An edit is placed by the whole worker crate once its build succeeds, so a
  change whose build failed, in either crate, still takes its tier with the build after it. The
  old host now runs until the new build succeeds, so a build error leaves its window on screen,
  on `R` and on Windows too: the host runs from a staged copy of its executable, started as
  `flui run` starts a desktop application, with the library path `cargo run` sets but not its
  `CARGO_*` variables, `[env]` or runner, instead of by `cargo run`. The reason is printed with
  the step, and a failed build reports the compiler's errors in `run.reload` and to
  `flui_reload`, where it reported none. A host package of several binaries runs its
  `default-run`, the binary `flui run` without hot reload starts, and one without it is refused
  as the run starts.

### Removed

- **`flui-hot-reload`**: `timing::SOURCE_DEBOUNCE` and `timing::ANDROID_SCENE_DEBOUNCE`. Source
  watching is `flui run`'s, which keeps its own debounce; nothing read these.
- **`flui-hot-reload`**: `HotReloadTier` and `HotReloadOutcome`, which nothing read; the tiers
  are ADR-0393's and the host derives them. **`flui-runtime`**: `reload::ReloadTier`;
  `UiCommandSender::request_hot_reload(tier)` is `request_reassemble()`, the one reload a UI runtime
  runs.

### Fixed

- **`flui-app`**, **`flui-view`**, **`flui-runtime`**: the outcome of a reassemble names the view
  types still behind once the frame after it ends, as ADR-0394 §2 states, not the ones the
  reassemble's pass left: that frame adopts by the parent's view each element the pass could not
  adopt by its type, a generic view's among them, which the outcome used to name on every edit.
  `BuildOwner::behind`, `WidgetsBinding::behind` and `UiRuntime::behind_entered` read what is
  behind from the tree as it stands.

- **`flui-hot-reload`**: a rebuilt worker is no longer missed by an idle host. The frame the
  artifact watcher's wake drew read the artifact only once the driver's poll interval had passed
  since the previous frame's read, so a rebuild that landed just after a frame went unseen until
  something else drew; and a rebuild that landed between making the hook and its watcher thread
  starting became the watcher's baseline and never woke the host.
- **`flui-cli`**: an application that exits while `flui run` rebuilds beside it is reported as
  that exit (`run.app.exit` with its code, and its last output), before the build that replaces
  it starts.
- **`flui-cli`**: on Linux a build no longer starts the next one. `flui run` took the read of
  `Cargo.toml` that every build makes, which Linux reports as an open, for an edit, so after each
  build it rebuilt and restarted the application again.
- **`flui-cli`**: `flui run` keeps seeing edits to `Cargo.toml` after an editor saves it by
  renaming a new file over it, and an overflowing event queue is a change to every watched path
  instead of a lost one. A worker host that exited while the worker built is reported as that
  exit before its successor starts.
- **`flui-cli`**: a dropped connection to an app's agent shuts its socket down (a Unix socket or an
  `adb` forward; not yet a Windows named pipe),
  so `flui mcp` reconnecting to a restarted app, and `flui run`'s build reports, no longer leave
  the old connection's socket and reader thread open until the app closes its end.
- **`flui-cli`**: `flui mcp` no longer loses a call that acts (`flui_act`, `flui_motion`) on the
  first try after the app restarted: a connection whose app closed its end sends nothing and the
  call goes on a new one, where it used to fail with the closed connection's error.
- **`flui-app`**: a development restart ends the earlier application's tasks and workers. Each
  one its services spawned is cancelled, whoever holds its handle; the running ones are waited for
  by the shutdown deadline, one a pool still holds queued never starts, and a `TaskSpawner` the
  earlier application kept refuses with `SpawnError::ShuttingDown`. They used to hang under the
  loop's pools, which a restart keeps, and ran on into the later application. The loop's exit
  ends them the same way.
- **`flui-app`**: a development restart whose install into the kept main window commits in a
  later owner turn reports its outcome once that install settles: `Restarted` when it commits,
  `RestartFailed` when it fails, with what the restart composed retired. It used to report
  `Restarted` at once and send a later failure to the window-error observer.
- **`flui-app`**: a development restart gives the later application a fresh font collection: the
  bundled faces and the host's, without a new scan. A face the earlier application registered no
  longer stays resolvable after it, and the bytes the later application registers again are
  not held twice. A family it registers that the host also has now joins the host's family,
  where at a start the host's copy is skipped.
- **`flui-runtime`**, **`flui-app`**: a reassemble whose pass panics in one presentation still
  reassembles the others, merges what they adopted and requests the redraw. The loop then
  records the reassemble and raises the first panic, and the wake that caught it reports the
  outcome. It used to stop at the panicking presentation, so the ones after it kept the earlier
  build's elements and the loop lost the outcome. `UiRuntime::perform_reassemble_entered` takes a
  `&mut FirstPanic` that holds the panic for its caller to raise.

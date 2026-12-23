### Added

- **`flui-protocol`**: `Qualified` is a handle with the run of the app it is of, written `w1/e12@7f2m`:
  a `RunMark`, the last four characters of the run's `Epoch` (`Epoch::mark`).
- **`flui-driver`**: `Row::read` reads a call's parameters as a front end's caller wrote them, and the
  `Arguments` it answers give them out for the run their handles are of alone (`Arguments::for_run`),
  `stale` for another. `Row::qualify` and `qualify_refusal` write the mark on an answer and on a
  refusal.

### Changed

- **`flui-cli`**: each handle `flui mcp` and `flui drive` give names its run, `e12@7f2m`, and one of
  another run is refused. `flui drive` used to tap whatever the restarted app had numbered so. A handle
  without its mark is refused `invalid_argument`
  ([ADR-0502](/docs/adr/ADR-0502-a-handle-a-front-end-shows-carries-a-mark-of-its-run.md)).
- **`flui-driver`**: every request of a connection names the run its hello named, so an app that took
  the place of another refuses it. `Row::text` takes the run whose handles it writes, and
  `Error::Stale` says of what `kind` its `handle` is.
- **`flui-protocol`**: protocol 0.63. The hello names the run by its `epoch` alone: `run_tag`, `RunTag`
  and the launch value `FLUI_AGENT_RUN_TAG` of protocol 0.56 are gone.
- **`flui-protocol`**: an entry of the application's trail is a handle, `TrailEntryId`, written `t47`: `id` in
  a `TrailEntry` where `seq` was a number, and `since` in `Trail` and `TrailParams`. `flui mcp` and `flui
  drive` write it with its run, `t47@7f2m`, so `app.trail` is not read on in another run of the app.
- **`flui-protocol`**: `tree::element_line` and `tree::outline_within` take the run of the elements they
  write.
- **`flui-cli`**: a call that names a place in one run of the app and no handle is refused by `flui mcp`
  and `flui drive`: a place in a journal (`since`, of `window.log`, `input.journal` and
  `window.announcements`), a node of an inspected tree (`root`) or a point (`--at`, a target's `point`)
  names its `window` too.
- **`flui-cli`**: `flui record --window` and `flui perf record --window` take the window with its run,
  `w3@7f2m`, as `flui drive window list` prints it, and refuse one of another run.

### Fixed

- **`flui-cli`**: `flui mcp` tells a page that was loaded again from one it connected to again, where it
  took each new connection to a page for a new page and refused every handle it had shown.
- **`flui-cli`**: a `flui mcp` that was started again refuses the handles its client kept from an app
  that is gone, where it took them for the ones of the app it found.

# ADR-0594: A binary holds the drawing of a payload only where the program records one

- **Status:** Proposed (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0097](ADR-0097-no-process-global-state-gate.md) (process-global state; §1 here adds a kind of `static` to its §2, and the
  pair of links is written when this record is accepted),
  [ADR-0333](ADR-0333-a-display-list-keeps-large-payloads-beside-its-commands.md) (the payload
  buffer whose two functions carry the marks),
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md) (the
  other part of a binary that only some applications use),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) (what a public API may name of wgpu,
  which weighs on option 3),
  [ADR-0394](ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md) (one copy of
  the framework under hot reload)
- **Sources:** `llvm/llvm-project@ea7d852a70` `llvm/docs/Passes.md:378-382` (the `globalopt` pass:
  it "transforms simple global variables that never have their address taken", marks them constant
  and deletes the ones only stored to); `rustc 1.101.0`, LLVM 23.1.8

## Context and problem statement

A `flui create` counter draws rectangles and text. Its release binary also holds the replay of 3D
scenes, the tessellation of mesh gradients and the drawing of vertices and sprite atlases:

| Fact | Evidence |
|---|---|
| Every draw is an arm of `DrawOp`, its larger data an entry of the list's payload buffer, and the frame path matches over all of them | `crates/flui-painting/src/display_list/payload.rs`, `crates/flui-engine/src/painter/`, `record/`, `replay/` at `b74edc795` |
| A linker keeps what a reachable function names, so each arm keeps its recorder, its replay, its caches and their drop glue | the release counter's symbols |
| 254,327 bytes of the counter's symbols name 3D, and 36,107 name mesh gradients | `nm` over the counter of `b74edc795`, Linux x86_64, linked unstripped |
| Every feature of 3D adds to every application, whether it draws a scene or not | the `size` job over `main` |
| A payload enters a buffer through one function, `into_stored` of a sealed trait, and is read through one other, `from_stored`, or in a match over the kinds inside `flui-painting` | `payload.rs` |

What keeps the code of a kind of payload out of a program that never records one?

## Decision drivers

- An application that draws no scene carries no scene's code, and its author states nothing.
- An application that draws one gets it in every build mode, on every target, with no set-up.
- The frame path gains no allocation, lock or indirect call.
- A mistake is loud: a drawing is never left out in silence.
- The next kind of payload is covered by being declared.

## Considered options

1. Keep the arms (today).
2. A Cargo feature per kind.
3. The 3D values, the 3D widget and the replay of 3D move into a crate above the engine, and a
   scene carries a reference to the table of functions that draws it, which only its constructor
   names.
4. A mark per kind of payload, set where a payload enters a list and asked for where one is read,
   which a whole-program optimiser folds away when nothing sets it.

## Decision

Chosen option: 4, because it covers every kind at one seam, changes no API and moves no code,
while 3 covers 3D alone and publishes a trait over GPU types to do it.

### §1. Each kind of payload has a mark

`flui_foundation::reached::Reached` is a flag with two operations: `mark` sets it, `expect_marked`
panics when it is not set. It goes from false to true once and has no way back. Each is a private
`static`, one per kind of payload. These statics are process-global state that ADR-0097 §2
permits: a mark says that the program came to a line of its code, which is a fact of the program
and not of a UI runtime, and the one thing it decides is whether a reader panics.

### §2. A type sets the mark and asks for it

```rust
pub struct Recorded<T>(T); // the field is private to its module

impl<T: MarkedKind> Recorded<T> {
    pub(super) fn new(payload: T) -> Self; // marks the kind
    pub(crate) fn read(&self) -> &T;       // panics where the kind is not marked
}
```

Every variant of a list's payload entry holds a `Recorded`, so a payload is read through `read`
alone: a list's reader through `DrawCommand::payload`, and the fingerprint, the finite check, the
comparison with the last entry and the depth of live surfaces in their matches over the kinds. A
clone, a drop and a print of an entry do not ask, so their code stays. A
reader that asks for nothing does not compile. `payload_kinds!` in `payload.rs` declares the
kinds and their marks.

The engine keeps what it records of a scene in a `SpatialOp`, made from a list's
`SpatialPlacement` alone. Replay asks `Payload::expect_recorded` for that kind before it prepares
or draws one, and before it joins scenes encoded on a worker. A mark of the engine's own, set
where the operation is made, is not enough: the optimiser would have to fold the first mark, drop
the maker behind it and only then fold the second, and in the counter it did not.

An entry comes to exist in `Recorded::new` or as the clone of one that did: a list appended to
another, a retained or a cached list and an owned command copy entries, and no list is decoded
from bytes. One case is left. A scene plugin (ADR-0311) is an image with its own copy of the
framework and its own marks, so the host's are not set by what the plugin records.
`DisplayList::accept_from_other_images` marks every kind. `AppConfig::dev_scene`, which installs any
hook that lends scenes of another image, calls it, and so does the plugin loader, which a program can
use without that hook, before
the first scene. A host that does either holds the drawing of every kind. An
entry whose kind is not marked is a defect, and a reader that meets one panics with `BUG:` in
every build.

### §3. The mark is relaxed

A list is recorded on the owner thread and may be read on the raster thread. The mark is set
before the entry exists, and the list reaches the other thread through a channel or a lock,
which orders everything before the hand-over ahead of everything after it. A relaxed load after
that cannot read the value from before the mark, so the mark needs no ordering of its own. On
x86_64 and AArch64 the load is a plain load of a byte.

### §4. What each build gets

| Build | What happens |
|---|---|
| `lto = "fat"`, which the `flui create` templates write for release | the optimiser sees the whole program; a mark nobody sets is a constant, the reader ends in its panic, and the code behind it is not in the binary |
| `lto = "thin"`, `lto = false`, a development build | nothing is left out, and the program does the same |
| wasm32 in release | as the first row: the templates' profile applies to it |
| Hot reload | one image holds the framework (ADR-0394), so the marks are one, and a development build leaves nothing out. A scene plugin is the exception of §2 |

### §5. The pipelines' warm-up does not ask

A mark is false when an application starts, also in one that will draw a scene, so code that
prepares for a first scene cannot ask for it: the first scene would be slower for it. The
warm-up's pipelines for scenes and their shaders' text stay in every binary.

### Consequences

- Good, because the counter's Linux binary goes from 25,178,920 to 24,792,984 bytes
  (385,936, 1.5%) and its wasm32 module from 16,765,091 to 16,419,691 (345,400, 2.1%), measured
  over `af782c66a` with the `size` job's commands on one machine.
- Good, because a feature added behind one of the kinds costs an application that does not use it
  close to nothing.
- Good, because an author learns nothing new.
- Bad, because it rests on an optimisation the compiler does not promise. The `size` job checks it
  (Confirmation).
- Bad, because a build without whole-program optimisation gains nothing.
- Bad, because each read of a payload loads a byte, tests it and branches. Four of `flui-rendering`'s
  five perf tests hold their recorded instruction counts with it; the fifth fails in the same way
  without it, by the ratio of a layout that reads no payload. No scenario counts the instructions of
  the engine's reads.
- Neutral, because option 3 stays open. It is the shape for the day an application brings GPU
  passes of its own; the marks would then cover the kinds that stay.

### Confirmation

- A payload is behind `Recorded::read`, so the compiler refuses a reader that does not ask, and a
  kind that `payload_kinds!` does not declare has no entry to be kept in.
- `the_host_reads_a_payload_the_plugin_recorded` holds the scene plugin.
- `a_value_read_before_its_making_is_marked_is_refused_aloud` holds the panic. The hand-over of §3 is
  reasoned and not tested: a test cannot tell a relaxed store that a channel orders from a stronger one.
- The `size` job fails when one of the five functions through which scenes, card groups, mesh
  gradients, vertices and atlases are drawn is in the counter's unstripped Linux binary. Each is
  `#[inline(never)]`, so its name stands for its code, and each has to be in the sources still, so that
  a rename cannot empty the check. The wasm32 module is held by its size alone.

## Pros and cons of the options

### 1. Keep the arms

- Good, because nothing is added to the frame path.
- Bad, because each drawing feature is paid for by every application.

### 2. A Cargo feature per kind

- Good, because the compiler leaves the code out in every build mode.
- Bad, because the author has to know which feature a widget needs, and a list that names a kind
  the build lacks has to fail at run time.
- Bad, because features unify over a build: a dependency that turns one on turns it on for all.

### 3. A scene carries the functions that draw it

- Good, because removal is by reachability, which a linker does in every build mode.
- Good, because an application could draw GPU content of its own through the same trait.
- Bad, because the constructor of a scene is in `flui-painting`, below the engine, and cannot name
  the replay: values, widget and replay move above `flui-engine`, and live surfaces, the frame
  graph, early depth and picking go through a public trait that names wgpu types (ADR-0089).
- Bad, because it covers 3D alone: mesh gradients, vertices and atlases are drawn by the engine's
  own batches.
- Neutral, because by the counter's symbols it could remove at most the 254,327 bytes that name
  3D, of which option 4 leaves about 60,000. It was not built.

### 4. A mark per kind of payload

- Good, because one seam covers every kind, with a macro that declares them.
- Good, because no public signature changes.
- Bad, because the effect is invisible in the source: a reader has to know that the question
  stands there for the linker.

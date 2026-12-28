# ADR-0554: An application that runs its own loop turns an interface and draws it on its own GPU device

- **Status:** Proposed (2026-12-28)
- **Date:** 2026-12-28
- **Related:** [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md) §1 (the frame transaction
  this host calls, in a crate with no host edge),
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1, §4, §8 (one
  context, a frame settled by its epoch, a lost device),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) §2, §5 (`wgpu` in no Stable signature),
  [ADR-0151](ADR-0151-platform-layer-boundary-and-names.md) §10 (one call point for user code),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (whose frame a GPU error belongs to),
  [ADR-0444](ADR-0444-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md)
  (the opposite direction: foreign content in a FLUI scene)
- **Sources:** `flutter/flutter@3.50.1`, `linebender/xilem@main`, `slint-ui/slint@master`,
  [Qt 6 `QQuickRenderControl`](https://doc.qt.io/qt-6/qquickrendercontrol.html), the crates.io index,
  all read on 2026-12-28

## Context and problem statement

`run_app` owns the thread, the window, the clock and the GPU device. A game engine, a video tool or
a plugin host already has all four, and today it can only hand FLUI the whole window.

The pieces below the host are separate already. `UiRuntime::pump` is one frame on a time and a sink
the caller gives (`crates/flui-runtime/src/ui_runtime/pump.rs`), `UiRuntime::next_wake` says when the
next one is due, and an offscreen slot of `GpuContext` draws a scene into a texture
(`crates/flui-engine/src/gpu_context/offscreen.rs`). Three things are missing:

- a host other than `flui-app` and the test kit: only those two may depend on `flui-runtime`, and
  `flui-app` brings `flui-native` with every window system it speaks to;
- a context on a device somebody else made. `GpuContext::from_device` is crate-private, and a context
  takes the device's uncaptured-error handler and its device-lost callback, of which wgpu keeps one
  each, so on a shared device it would silence the application's own;
- a texture handed out: an offscreen slot's texture is read back to memory and never lent.

What does an application with its own loop call, who owns the time and the device, and what does each
side promise the other?

This record covers a loop with no FLUI window. A FLUI view inside a native window of a foreign
application (an `NSView`, a child `HWND`) stays the open question of "Add-to-app" in
[gaps](../gaps.md); it needs the same turn plus the focus, input method and accessibility of that
window.

## Decision drivers

- An interface at rest costs the application's frame nothing: no scene, no pass, no allocation. An
  engine draws at 144 Hz whether or not the interface changed.
- One source of time. A paused game pauses its interface, and a replay of the same inputs at the same
  times gives the same frames.
- Accepted work ends: a frame the application drops still settles, or the runtime waits for it.
- The application's device stays the application's: its error handler, its loss callback, its limits.
- An engine may update on one thread and render on another.
- `wgpu` appears in no Stable signature, and nothing new enters `run_app` or its binary.
- No game loop, fixed timestep, entity system or simulation clock enters the framework.

## What others do, and what their hosts trip over

| Framework | Shape | What it leaves to the host |
|---|---|---|
| Flutter (`embedder.h:1968-2018`, `:3404`, `:3500`) | The engine posts tasks with a target time, and the host returns each on the right thread (`FlutterEngineRunTask`); vsync is a baton given back by `FlutterEngineOnVsync`; a compositor supplies backing stores | Running a scheduler for the engine: threads, a sorted task queue and batons that must each come back once |
| Qt `QQuickRenderControl` | `polishItems`, `beginFrame`, `sync`, `render`, `endFrame` by the host, on an adopted device | The order of five calls, two signals that mean different subsets of them, and focus the host must force |
| Masonry (`masonry_core/src/app/render_root.rs:352-364`, `:674`, `:696`, `:1121`) | `RenderRoot` with `handle_*_event`, `redraw`, `next_timer_deadline` and a sink of signals; the clock can be the host's | Combining `RequestRedraw`, `RequestAnimFrame` and the timer deadline into one decision when to call again |
| Slint | A `Platform` and a `WindowAdapter` the host implements, or a device it gives (`WGPUConfiguration::Manual`), in modules named for the wgpu major and declared unstable | A process-wide platform; its example inside Bevy draws in software and copies the pixels every frame (`examples/bevy/bevy-hosts-slint/main.rs`) |

Two defects repeat: the host is asked to assemble one decision out of several signals, and it holds
tokens it can lose. The shape below has one call and no token the host has to give back.

## Considered options

1. Export `UiRuntime`, `FrameSink` and `GpuContext` to applications as they are.
2. A host trait the application implements, which FLUI's loop calls (Slint's `Platform`).
3. A task runner the application serves (Flutter's embedder).
4. A crate with a turn that returns when to call again, and frames that are values drawn on the
   application's device (chosen).

## Decision

Chosen option: 4, because the application calls and is never called except to be woken, and because
Rust can make the frame a value whose `Drop` settles it, so the token the other designs hand out
cannot be lost.

### 1. `flui-embed` is a host beside `flui-app`

A new crate of tier H, kind `evolving`, over `flui-runtime`, `flui-engine` and `flui-widgets`. It
forbids itself `flui-native` and `flui-app` (`reach-forbid`), and `flui-runtime` lists it in
`allowed-dependents`. An application adds it itself, as it adds `flui-sdk`; the facade does not
re-export it. It is not a feature of `flui-app`: a feature would keep `flui-native` in the graph of an
engine that has a window system of its own, and would put `wgpu` in a signature beside Stable ones.

The feature that admits `wgpu` types is named for their major, `wgpu-31`, as ADR-0089 §5 asks.

### 2. One call moves the interface

```rust
let mut ui = EmbeddedUi::try_new(EmbedOptions::new(size, scale).on_wake(wake), root)?;

ui.input(PlatformInput::Pointer(event)) // -> InputHandled::{Yes, No}
ui.resize(size, scale)?;
let turn = ui.turn(now);
```

`Turn` holds everything the application decides on:

```rust
#[must_use]
pub struct Turn {
    /// The interface changed: draw this. `None` leaves the texture as it is.
    pub frame: Option<EmbeddedFrame>,
    /// When to call `turn` again if nothing else happens.
    pub next: NextTurn,
}

pub enum NextTurn { Now, At(Instant), WhenWoken }
```

`turn` drains accepted commands, serves due deadlines and runs the frame transaction only when a
frame is owed; otherwise it runs the background turn. An application that draws continuously calls it
every iteration and may ignore `next`. One that sleeps waits for `next`, its own events or `wake`,
which any thread may call and which only schedules.

`EmbeddedUi` is `!Send`: it stays on the thread that made it, as every `UiRuntime` does. `turn` takes
`&mut self` and `input` too, so a callback of the interface cannot call back into either.

What the interface asks of its surroundings (a cursor, an input method, a clipboard, a haptic) goes
through the seams every host has: the cursor and the text-input target are read from `EmbeddedUi`
after a turn, and the rest are capabilities the application registers
([ADR-0152](ADR-0152-capability-seam-revised.md)). One it does not register answers the
typed `Unsupported` it answers on any host. There is no window to move, minimise or go past, so window
commands are refused at admission and a menu stays inside the interface.

### 3. The application's time is the only time

`now` sets the runtime's clock, and every deadline, gesture, animation and frame reads that clock and
no other. An application that passes simulated time pauses, slows and replays its interface with it.
A `now` before the last one is taken as the last one; the turn never runs backwards and never panics
for it. Time does not move between turns: input that arrives between two is stamped by its event and
served at the next.

### 4. A frame is a value that settles itself

`EmbeddedFrame` is `Send`: it holds the scene's publication, which an engine moves to its render
thread. Drawing it, or dropping it, settles it with the runtime through a mailbox both share, and the
runtime commits or repaints by the rules every raster side follows (ADR-0305 §4). Dropped undrawn it
settles as `SubmitVerdict::NotShown`: the interface commits nothing and offers the version
again. At most two are
alive; while they are, `turn` returns no frame, its `next` is `WhenWoken`, and settling one wakes.

There is no settle call to forget, no baton and no count for the application to keep.

### 5. The interface is drawn into a texture the engine keeps

```rust
let mut painter = EmbeddedPainter::try_new(HostDevice { instance, adapter, device, queue }, format)?;

painter.draw(frame)?;              // submits on the application's queue
let view = painter.texture();      // sampled by the application, premultiplied alpha
painter.composite(&mut encoder, &target_view)?; // or blended over its target in one pass
```

The texture is the slot's retained image, so a small change draws its damage and an interface at rest
draws nothing: the application samples what is there. It is cleared to transparent, so it stands over
a scene as an overlay or on a surface inside it.

`draw` submits on its own. Work the application submits after it sees the new pixels, and work
submitted before does not, which is the order of the calls. A resized interface gets a new texture
with the first frame of the new size; until then `texture()` is the old one, never an empty one.

### 6. A borrowed device keeps its owner's handlers

A device the application gives is held under a third `DeviceRecipe`, `Adopted`:

- `try_new` checks the features and limits the engine needs and refuses with a typed error naming
  each one missing. It asks for no device of its own as a fallback.
- The context installs neither the uncaptured-error handler nor the device-lost callback. It finds
  the errors of its own work with error scopes, which hold the calling thread's errors alone, and an
  error of the application's work never reads as a frame's fault.
- It never rebuilds the device. After a loss `draw` answers `DeviceLost` and settles the frame as
  lost; the application makes its device again and gives it to `painter.replace_device(…)`, and the
  next turn redraws the interface whole.
- It destroys nothing it did not make.

The types are those of `wgpu` 31. Rust makes a device of another major a compile error, and Bevy
0.20 and `egui-wgpu` 0.38 are on 30, so an engine on another major cannot share a device
until both are on one. Such an application gives `EmbeddedPainter` a device of its own on the same adapter and
passes the pixels by an external surface or a readback. The crate states this first in its
documentation, since it is the first thing an engine's author meets.

### Consequences

- Good, because an engine pays for its interface only when the interface changes.
- Good, because the same inputs at the same times give the same frames under `run_app`'s transaction
  and under this one: both are `UiRuntime::pump`.
- Good, because the graph of an application that embeds holds no window system of FLUI's.
- Bad, because the retained texture costs its size in memory (8 MiB at 1080p and four bytes a pixel) and the
  application one blended quad a frame.
- Bad, because a third caller of the owner turn joins the runner and the test kit. The steps are
  shared (`flui_runtime::owner_turn`), and `flui-embed` adds none of its own.
- Neutral, because the crate stays `evolving` until two applications outside this repository use it.

### Confirmation

- The compiler: `EmbeddedUi` is `!Send` and `EmbeddedFrame` is `Send` (`static_assertions`); `Turn` is
  `#[must_use]`; a compile-fail case shows that a callback cannot
  hold `EmbeddedUi` while `turn` runs.
- `managed_and_embedded_runs_draw_the_same_scenes`: one recorded script of input, resizes and times
  through `Headless` and through `EmbeddedUi` gives equal scenes.
- `an_interface_at_rest_draws_nothing`: 1000 turns with nothing due give no frame, no submission and,
  by `CountingAllocator`, no allocation.
- `a_dropped_frame_is_offered_again` and `two_frames_held_stop_the_third_until_one_settles`.
- `an_error_of_the_application_is_not_a_frames_fault`, and its reverse, on lavapipe with the
  application's own handler installed.
- `a_lost_device_is_replaced_by_the_application`, by a readback before and after.
- `examples/host_loop`: a loop of its own that draws a turning cube, the interface over it and the
  same interface on a face of the cube, on one device. A test runs it offscreen.
- The crate's `reach-forbid` states the edge it may not grow.

## Pros and cons of the options

### 1. Export the runtime, the sink and the context

- Good, because it adds no code.
- Bad, because the application writes the turn itself (admission, background turns, settlements, floors
  and retries), which is most of what `flui-app` is, and each will write it differently.
- Bad, because every internal change of the three becomes a break for it.

### 2. A host trait FLUI's loop calls

- Good, because one abstraction would serve windows and embedding.
- Bad, because the loop is still FLUI's: an engine that owns its loop has nothing to implement it on.
- Bad, because Slint shows the end of it: a platform per process, and a frame copied through memory.

### 3. A task runner the application serves

- Good, because it scales to many threads, which is why Flutter has it.
- Bad, because it exports a scheduler. FLUI has one owner thread, and a task runner would bring back
  the questions that thread answers: which thread, in which order, returned how many times.

### 4. A turn that returns when to call again

- Good, because there is one call and one answer, and an engine's loop already has that shape.
- Good, because a paused, slowed or replayed interface needs no mode: it is the time passed in.
- Bad, because a deadline is as exact as the application's loop: a turn called late serves it late.

## More information

Left for later records, each with its first user: several interfaces on one painter (the context
already serves slots), accessibility under a foreign window's tree, and the native view of
"Add-to-app".

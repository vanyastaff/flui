# ADR-0554: An application that runs its own loop turns an interface and draws it on its own GPU device

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-28
- **Related:** [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md) §1 (the frame transaction
  this host calls, in a crate with no host edge),
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) §1, §4, §8 (one
  context, a frame settled by its epoch, a lost device),
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) §2, §5 (`wgpu` in no Stable signature),
  [ADR-0151](ADR-0151-platform-layer-boundary-and-names.md) §10 (one call point for user code),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  (whose frame a GPU error belongs to),
  [ADR-0464](ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md) (a window presents a copy of its retained image),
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
let options = EmbedOptions::new(size, scale, now).on_wake(wake);
let mut ui = EmbeddedUi::try_new(options, root)?;

ui.input(PlatformInput::Pointer(event)); // -> InputHandled::{Yes, No}
ui.resize(size, scale)?;
let turn = ui.turn(now);
```

**Whose a pointer is.** `input` answers `Yes` when something of the interface takes the pointer where it is: the
render tree's own answer, so a label or a button does and a translucent region does not. The
answer of a press holds for its contact until the end, and that of a pinch or a swipe for it, so a drag that leaves a
slider still moves it, and a turn of the scene does not stop where it passes under a panel. A wheel is asked
anew each time, except that the list it turns keeps it until it rests. Before the first picture and while the
interface is hidden a press is the application's. An application that gives its scene
only what was answered `No` needs no geometry of the interface; one whose scene is touched too gives each
contact's event by itself, since a frame of several has one answer. A key is `Yes` when a widget or a
shortcut handled it.

`Turn` holds everything the application decides on:

```rust
#[must_use]
pub struct Turn {
    /// The picture changed: draw this. `None` leaves the texture as it is.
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

When the next turn is due is already one answer of the runtime (`has_pending_work` and `next_wake`),
which the test kit's host reads as well (`UnsettledCauses::wake`). The choice between a frame, a background
turn and nothing becomes a function beside them, tested against that list, so the two cannot disagree.
`flui-app` keeps its own gate, which also paces by a display. Pacing is the one part
an embedded interface does not have: its display is the application's loop.

`EmbeddedUi` is `!Send`: it stays on the thread that made it, as every `UiRuntime` does. `turn` takes
`&mut self` and `input` too, so a callback of the interface cannot call back into either.

`flui-embed` implements `PlatformWindow` for an interface with no window of its own: its state is what
the application said (size, scale, visible, focused). The application's window is not the interface's to
change, so `ctx.window()` answers `None` as in any tree without a window, and a menu stays inside the
interface. What the interface asks of its surroundings goes through the seams every host has: the
cursor and the text-input target are read from `EmbeddedUi` after a turn, and the rest are capabilities
the application registers
([ADR-0152](ADR-0152-capability-seam-revised.md)); one it does not register answers the typed
`Unsupported` it answers on any host.

### 3. The application's time is the only time

`EmbedOptions` takes the first `now`, and each `turn` sets the runtime's clock to its own. Every
deadline, gesture, animation and frame reads that clock and no other, so an application that passes
simulated time pauses, slows and replays its interface with it. `ManualClock` gains a constructor with
a given start (`starting_at`), since today it starts at the instant it is made.

- A `now` before the last one is taken as the last one. The clock never runs back and never panics
  for it.
- Input carries an `EventTime`, the offset from the first `now`; `ui.event_time(instant)` makes one.
  A key is delivered when it is handed over, since the application asks at once whether it was used; a
  pointer too, unless a frame is not on the screen yet: then the turn that hears of its end delivers it
  (ADR-0305 §4).
  One later than the last turn brings the clock to its own time first, so an application that collects
  its input between two turns has a long press at its time all the same.
- Between turns the clock moves only with the events.

### 4. A frame is a value that settles itself

`EmbeddedFrame` is `Send`: it holds a scene, the damage it owes, the time its motion tracks stand at and
an epoch, and an engine moves it to its render thread. Drawing it, or dropping it, settles it through a
link the interface and its painter share (§5). There is no settle call to forget and no token to give
back.

- **Dropped undrawn**, a frame settles as skipped, a verdict of its own beside the raster ones
  (`SubmitVerdict::Skipped`): the interface commits nothing, and the next `turn` offers what it owes
  again. It counts toward no backoff, since the application chose it; `NotShown` would. An application
  that stops drawing for a while, a loading screen, says `ui.set_visible(false)`, and `turn` offers
  nothing until it says otherwise. One that drops every frame without saying so, and turns at once on
  the wake, has a loop that runs without a pause while there is nothing to show: the docs of `turn`
  and `set_visible` say so, and `examples/host_loop` hides the interface while its window is covered.
- **Every settlement wakes**, a drop too: the `next` a turn answered was computed before the frame was
  drawn or dropped, and a loop that sleeps on it would never offer the frame again. The in-flight floor
  of ADR-0305 §5 is not owed: it guards a settlement whose wake is lost, and here `Drop` cannot lose
  it.
- **Two may be alive.** While they are, `turn` holds the next frame back and `next` is still the
  earliest deadline, because a long press or a timer does not wait for a renderer.
- **Order.** The painter draws frames in the order of their epochs. One older than the last it drew
  settles as skipped, or the texture would go back in time with nothing to repaint it. A skipped frame
  settles its own record and no other: `settle_frame` takes the older records with the one it finds,
  which is right for a frame that was drawn and would strand the older of two frames when the newer is
  dropped first.
- **Motion tracks** (ADR-0439) have no clock of their own on the render side: a track on its way yields
  a frame each turn until it rests. Such a frame holds the scene last built, which is shared and not
  copied, and has an epoch and a record as any other. A sink that answers for tracks during the pump
  (`FrameSink::draw_tracks`) cannot say what becomes of a frame drawn later, so the interface keeps the
  tracks moving, and hit tests at the time last drawn, until the frame at rest is settled as drawn.
- A frame that outlives its interface settles into a link nobody reads.

### 5. The interface is drawn into a texture the engine keeps

```rust
let mut painter = EmbeddedPainter::try_new(ui.link(), host_device, format)?;

painter.draw(frame)?;              // submits on the application's queue
let view = painter.texture();      // sampled by the application, premultiplied alpha
painter.composite(&mut encoder, &target_view, format); // or blended over its target in one pass
```

`PaintLink` is `Send` and moved into the painter. `ui.link()` makes one each time it is called, and the
interface listens to the newest, so it has one painter at a time and never waits for the last one:

- An application that dropped its painter, restarted its render thread or closed a screen, makes the
  next with `EmbeddedPainter::try_new(ui.link(), …)`. Between the two the interface's turns go on and
  its frames settle by `Drop`.
- A painter whose link is no longer the newest answers `draw` with `Unlinked`, and the frame settles
  undrawn. One that was drawing as the link was made settles a frame that failed as skipped, and takes no
  image of an external texture from the painter that follows it.
- A new link and a new device each tell the interface that nothing stands of what it had shown. The
  interface answers with a whole frame at its next turn, at rest and with its time stopped too: a wait
  that a failed frame left is over with what failed it.
- What a drawn frame left out and the next may draw (`RedrawOwed`), and a fault a browser reports after
  the frame settled, travel the same way: the link says that a frame is owed and wakes. A window's
  executor does this for itself, and here no executor stands between.
- A frame holds the whole scene beside its damage, so a painter with nothing retained draws it whole.

An interface at rest draws nothing: the application samples what is there. The texture is cleared to
transparent, so it stands over a scene as an overlay or on a surface inside it. A small change draws
its damage alone. That needs a retained image, which an offscreen slot has not: it draws every frame
whole (`FramePlan::Direct`). So an embedded interface has a slot of its own kind,
`SlotTarget::Standing`. It runs the window slot's retained plan, and the retained image is itself what
the painter lends, with no blit after it.

What the engine keeps from one frame for the next (its transient pools) goes ten seconds after the last
frame. A window's executor turns by itself then. This one turns only inside a call of the application's,
so `composite` looks at the clock, and an application that samples the texture itself calls
`release_idle`.

`draw` submits on its own. Work the application submits after it sees the new pixels, and work
submitted before does not, which is the order of the calls. A resized interface gets a new texture
with the first frame of the new size that is drawn without a fault; until then `texture()` is the old
one, so the painter keeps both while it draws.

**After a fault** `texture()` is still the image the frame was drawn into, and what the fault left in it
may show until the next frame, which draws it whole. A fault of the first frame of a new size leaves the
old one, and takes the new one with it. A window never shows such an image, because it presents a copy of
the retained one (ADR-0464), and lets the retained one go. The painter lends the retained one itself: a
copy would double the memory of every interface to hide what a fault, already a defect or an exhausted
device, shows for one frame. A browser tells of a fault only after the frame settled. The old image has
gone by then, so what the fault left is what shows, and the next frame is drawn into another image, since
the fault may name this one itself.

**The colours in the texture are encoded.** The engine's shaders write what a window's surface stores: sRGB-encoded
colours, premultiplied by alpha. A texture of an sRGB format would encode them a second time, and every colour
would come out too light, so a standing slot refuses one. Most applications draw into an sRGB target or
one of floats, which take light, so `composite` decodes there: it divides by the alpha, decodes and multiplies
again. An sRGB view of the texture would decode in the sampler, and is not lent: it decodes a
premultiplied colour, which leaves a dark edge around whatever is translucent.

A hidden interface keeps its texture, also when the system is short of memory: the application may still
sample it. The application frees it by dropping the painter.

### 6. A borrowed device keeps its owner's handlers, and the engine hears through them

wgpu keeps one uncaptured-error handler and one device-lost callback a device, and the engine needs what
both hear: errors decide whether a pipeline is kept (`device/built_once.rs`), and a loss reaches no error
scope and no handler, only the callback (`wgpu-core`'s `ErrorType::DeviceLost`). The two stay the
application's, and `DeviceWatch` is what the engine hears through. An application that installs its
handlers itself gives them to the watch, which cannot then be forgotten:

```rust
let watch = DeviceWatch::install(&device, my_error, my_loss);
let host_device = HostDevice::new(instance, adapter, device, queue, watch);
```

`my_error` hears every error that is not the engine's, `my_loss` every loss. Where another part of the
application owns the handlers, it passes on what they hear:

```rust
let watch = DeviceWatch::forwarded();
// in the handler that is there already:
if !watch.takes(&error) { my_error(error); }
// in the device-lost callback that is there already:
watch.lost();
```

`takes` answers whether the error is the engine's: raised by a call the engine makes, inside a frame, a
constructor or `replace_device`, or on a thread it started (pipeline warm-up, the encode worker). Each
such thread carries a mark, which names the device's watch and the record (`FrameErrors`) of the painter
that is calling, so a frame's faults are found and classified on a borrowed device as ADR-0460 states,
with no error scope, and two painters that draw from two threads read neither the other's. Two cases are
the documentation's to state:

- wgpu runs the callbacks of finished work inside `Queue::submit`. An error that an application's
  `map_async` or `on_submitted_work_done` callback raises there, while the engine submits, is counted as
  the frame's.
- An error scope the application holds open around `draw` hears the engine's errors before any handler
  does. The next paragraphs say what is found without them.

**A device has one watch.** `DeviceWatch` is `Clone`, and every painter on a device is given a clone, two
interfaces and a painter made again included. `install` a second time replaces both handlers, as wgpu
does, and a painter whose watch was displaced answers `draw` with a typed error, as a context does
today (`DomainError::ErrorHandlerReplaced`), where the displaced handler can be told.

**A handler that forwards nothing** is not found by the constructor. wgpu does not say whether a handler
is installed, and an error raised on purpose to see who hears it panics in wgpu's default handler
(`default_error_handler`, `wgpu-core` 31.0.1 `src/error.rs:191`) or lands in the application's own as a
fault that is not one. What it costs is bounded: an error of the engine's reaches whatever handler the
application has, and a pipeline the device refused stays kept until `replace_device`. The
documentation of `forwarded` says so.

**A refused submission and a loss are found without either handler**, by the submission `draw` makes.
`Queue::submit` answers `None` for work it did not submit: work it finds invalid, and any work on a lost
device, which `wgpu-core` refuses before it numbers it (`src/device/queue.rs:1661-1663`). After a `None`
the engine submits nothing once more, and an empty submission is refused only by a lost device. Refused
again, `draw` answers `DeviceLost`. Accepted, the frame is a fault: nothing of it is committed and the
next one draws whole. A frame that is drawn pays nothing for this, an interface at rest submits
nothing, and a loss while it rests is found by its next frame or by the watch.

**A fault that repeats does not lose the device.** On a device of its own the engine answers the third
fault in a row with a rebuild, twice at most (ADR-0460 §2). A lent device it cannot rebuild: it would
only declare lost a device that works, the application would replace it and make its own scene again,
and the next one would be refused the same work. So on a lent device the third fault fails its frame,
as one past the rebuilds does, and the frames wait on the backoff until one is drawn.

**In a browser** the errors of a frame arrive after it, on no thread of it, so the engine reads them
from error scopes there, as it does on its own device (ADR-0460), and `takes` answers `false`.
Submissions always answer `None` there and are not asked. A loss is a promise any number may wait on, so
the engine waits on it beside the application and needs no callback passed on.

- `try_new` checks the limits the engine needs (WebGL2's, and no feature) and refuses with a typed error naming
  each one missing. It asks for no device of its own as a fallback.
- A feature the engine only prefers is no refusal: without it the engine draws another way, as it does
  on an adapter that lacks it. The error and the documentation name the two lists apart.
- Pipelines are warmed on the application's device, by threads the engine starts. `HostDevice` can
  turn that off for an application that plans its own loading time; pipelines are then built at first
  use.
- The engine's memory limit (ADR-0461) counts its own bytes and cannot see the application's, so
  the application sets it (`HostDevice::memory_budget`); unset, it is what the picture's size derives.
- `composite` records into the application's encoder, so an error there surfaces at the application's
  `finish` or `submit` and `takes` answers `false`.
- The context never rebuilds the device. After a loss `draw` answers `DeviceLost`; the application
  makes its device again, with a watch of its own, and calls `painter.replace_device(host_device)`.
- It destroys nothing it did not make.

The types are those of `wgpu` 31. Rust makes a device of another major a compile error, and Bevy
0.20 and `egui-wgpu` 0.38 are on 30, so an engine on another major cannot share a device until both are
on one. Such an application gives the painter a device of its own on the same adapter and passes the
pixels by an external surface or a readback. The crate states this first in its documentation, since
it is the first thing an engine's author meets.

### Consequences

- Good, because an engine pays for its interface only when the interface changes.
- Good, because the same inputs at the same times give the same frames under `run_app`'s transaction
  and under this one: both are `UiRuntime::pump`.
- Good, because the graph of an application that embeds holds no window system of FLUI's.
- Bad, because the retained texture costs its size in memory (8 MiB at 1080p and four bytes a pixel) and the
  application one blended quad a frame.
- Bad, because an application whose handlers are installed already passes on what they hear by hand, and
  one that forgets to is told by the documentation alone: a refused pipeline then stays kept.
- Bad, because a third host joins the runner and the test kit.
- Neutral, because the crate stays `evolving` until two applications outside this repository use it.

### Confirmation

- The compiler: `EmbeddedUi` is `!Send`, `EmbeddedFrame` and `PaintLink` are `Send`
  (`static_assertions`), `Turn` is `#[must_use]`, and `turn` and `input` take `&mut self`.
- Turn: `managed_and_embedded_runs_draw_the_same_scenes` (one script of input, resizes and times
  through `Headless` and through `EmbeddedUi`), `a_long_press_comes_due_while_two_frames_are_held`,
  `a_timeline_that_starts_in_the_past_delivers_a_double_tap`, `a_track_runs_to_rest_and_the_turns_stop`.
- Frames: `a_dropped_frame_wakes_a_loop_that_sleeps_and_is_offered_again`,
  `two_hundred_dropped_frames_leave_no_backoff`, `frames_drawn_out_of_order_leave_the_newer_picture`,
  `the_newer_of_two_dropped_leaves_the_older_its_answer`,
  `a_dropped_last_frame_of_a_track_is_drawn_again_at_rest`.
- Input: `a_contact_is_whose_it_began_on`, `two_contacts_are_answered_for_apart`, `a_hover_is_whose_it_is_over`,
  `a_hidden_interface_takes_no_press`, `a_mouse_released_elsewhere_hovers_again`, `a_pinch_is_whose_it_began_on`,
  `a_swipe_is_whose_it_began_on`, `a_wheel_heard_later_keeps_what_follows_it`,
  `a_wheel_is_of_what_it_turns`, `a_press_before_the_first_picture_is_not_heard_later`.
- Painter: `a_fault_is_drawn_over_whole_and_the_texture_stays_lent`,
  `a_resize_that_faults_keeps_the_old_texture`, `what_a_frame_left_out_is_drawn_at_rest`,
  `a_painter_made_again_draws_the_whole_interface`, `a_painter_with_an_older_link_draws_nothing`,
  `a_colour_is_the_one_a_widget_names_on_every_target`.
- Cost: `an_interface_at_rest_draws_nothing` (1000 turns with nothing due: no frame and
  no allocation by `CountingAllocator`), `a_change_draws_its_damage_alone` and
  `a_texture_is_drawn_alone_and_again_by_the_next_painter` by the engine's counters, and
  `an_interface_at_rest_gives_back_what_the_engine_kept`.
- Device, with the application's own handlers installed, on wgpu's no-op backend (it checks, refuses and
  loses as any other):
  `an_error_of_the_application_is_not_a_frames_fault` and its reverse,
  `a_pipeline_refused_once_is_built_again`,
  `a_loss_no_callback_passed_on_is_answered_by_the_next_draw` and
  `an_invalid_submission_is_a_fault_and_not_a_loss`, `two_painters_share_one_device_and_its_watch`,
  `a_replaced_device_redraws_an_interface_at_rest_with_its_time_stopped`.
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

### Error scopes on a borrowed device, for §6

- Good, because the application would install nothing.
- Bad, because scopes hold the calling thread alone, so warm-up and the encode worker would report to
  the application; a loss reaches no scope at all; and ADR-0460 already weighed scopes around each
  frame and declined their three allocations.

## More information

Left for later records, each with its first user: several interfaces on one painter (the context
already serves slots), accessibility under a foreign window's tree, and the native view of
"Add-to-app".

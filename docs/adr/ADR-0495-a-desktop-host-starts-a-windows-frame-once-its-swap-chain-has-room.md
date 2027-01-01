# ADR-0495: A desktop host starts a window's frame once its swap chain has room for it

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Revised:** 2026-12-24 (§2: a frame of an X11 window goes to the raster thread too, and holds its room until its present)
- **Supersedes:** [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)'s
  "Per-backend facts" only, its X11 and Windows row (the `Fifo` acquire does the pacing): the host's
  wait for room paces them.
- **Superseded-by:** [ADR-0514](ADR-0514-a-windows-frame-starts-as-late-before-its-refresh-as-its-frames-allow.md)
  for §2 only, what a frame waits for (room in the chain, and then its time, as late before its refresh as the
  window's frames allow) and when the renderer draws a tick beside it
- **Related:** [ADR-0356](ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md)
  (the same rule on Wayland, by the frame callback), [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §5 (the slot configures the surface and notifies its target) and §10 (where the executor runs),
  [ADR-0462](ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md)
  §2 (a mode that never blocks is paced by the fallback deadline),
  [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  (the presentation reports whose X11 completions this counts)
- **Sources:** Microsoft, [`IDXGISwapChain2::GetFrameLatencyWaitableObject`](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_3/nf-dxgi1_3-idxgiswapchain2-getframelatencywaitableobject);
  the [Present extension protocol](https://nxr.netbsd.org/xref/xsrc/external/mit/xorgproto/dist/presentproto.txt);
  Chromium at `913eaefa`, [`ui/gl/vsync_thread_win.cc`](https://chromium.googlesource.com/chromium/src/+/913eaefa55beab765aa1d99da170db474d8c63ca/ui/gl/vsync_thread_win.cc);
  GPUI 0.2.0, [`platform/windows/vsync.rs`](https://docs.rs/crate/gpui/0.2.0/source/src/platform/windows/vsync.rs)

## Context and problem statement

A swap chain holds a fixed number of presents between the application and the screen
(`FrameLatency`: two by default, one for `Low`). On X11 and Win32 the wait for the chain to give one
back was inside the frame: wgpu waits on DXGI's waitable object, and Mesa on a free image, as a
frame takes its texture. The executor ran that frame on the owner thread on both, so an animating
window held that thread for most of every refresh:

- the tree was built and painted from the input known before the wait, so each frame showed the
  pointer about one refresh older than it could;
- input, timers and every other window waited with it, and several animating windows waited in turn,
  which divides the frame rate between them;
- an X11 window the server does not draw may see a present completed about once a second, and held the
  application for as long.

Wayland had none of this, because its host asks a window for a frame only once the compositor
answers the last one's callback (ADR-0356).

When does a desktop host start a window's frame, so that nothing inside the frame waits for the
screen?

## Decision drivers

- The owner thread takes input: it may sleep only where a message, a wake or a deadline also ends the
  sleep.
- A frame shows the newest input when it starts as late as the chain allows.
- One window's screen must not slow another's.
- The platform says when the chain has room. A timer that guesses it drifts, and differs between
  displays.
- A system that stops answering (a driver fault, a hidden window) must not freeze a window for good.
- The rule holds inline and on a raster thread (ADR-0305 §10), and in the loops Win32 runs of its own.

## Considered options

1. The host holds a window's next frame back until the window's swap chain has room, by the system's
   own word: X11's completions, DXGI's waitable object.
2. Move the raster executor to its thread on X11 and Win32, where the wait blocks nobody's input.
3. A thread that waits for the display's refresh and posts a frame to each window, as Chromium
   (`IDXGIOutput::WaitForVBlank`) and GPUI (`DCompositionWaitForCompositorClock`) do.
4. Present in `Mailbox`, which waits for nothing, and pace frames by a timer.

## Decision

Chosen option: 1, because it is the only one that removes the wait instead of moving it, needs no
thread and no guess, and is the rule Wayland already follows. It stands under option 2 as well, which
stays open for what it buys on its own: encoding and submission off the owner thread.

§1. **A host that holds frames back is told of each swap chain.** The presenter calls
`SurfaceTarget::swap_chain_notify` right before the first present after every configure, at once where
the configure changed how many presents the chain holds, and with `None` once the surface has no chain
any more. It calls `pre_present_notify` before each present, so the host counts from the chain's first
one:

```rust
// flui-platform
#[non_exhaustive]
pub struct NewSwapChain { pub latency: FrameLatency, pub room: Option<RoomSignal>, pub mode: PresentedMode }
pub struct RoomSignal(/* an OwnedHandle on Windows, uninhabited elsewhere */);

pub trait SurfaceTarget: /* … */ {
    fn swap_chain_notify(&self, _chain: Option<NewSwapChain>) {}
}
pub trait DisplayConnection: /* … */ {
    fn waits_for_room(&self) -> bool { false }
}
```

`waits_for_room` answers `true` on Win32: DXGI's object is a semaphore, and each wait it satisfies
takes the room of one present, so one party waits on it. The engine then makes its instance with
`Dx12UseFrameLatencyWaitableObject::DontWait` and hands the host a duplicate of the handle.

A chain set to hold more presents releases the difference to that semaphore, and one set to hold fewer
takes nothing back from it (read off a chain on Windows). So the host is told of every change of the
latency, one taken back before a present included, and takes the difference itself, or a window switched
to `Low` would go on two presents deep.

§2. **Room is the system's word.** `flui_native::owner::frame_hold` holds the rule for both hosts.

| Host | A frame has room when | What ends the wait |
|---|---|---|
| X11 | the presents made on this chain, less the ones the server's Present extension completed, are fewer than its latency | the completion event, on the connection the loop polls |
| Win32 | the chain's waitable object gives it, counted against the presents made (`CountedRoom`) | the object itself, beside the messages in `MsgWaitForMultipleObjectsEx` |
| Wayland | the frame callback of the last present is answered (ADR-0356) | the callback |

A window without that word (an X server without the extension or a driver that numbers its presents its
own way, another graphics API than DX12 on Windows) has room always, and its frame ends in the
presenter's wait as before. On X11 it starts nine tenths of a refresh after the last one that drew at the
soonest, since a software driver does not wait there; the frames of a chain in `Mailbox` or `Immediate`
are the renderer's to space (ADR-0462 §2). A window nobody sees has room always too: a hidden or
minimized one presents nothing, and a covered Win32 one the frame a second it owes (ADR-0389). A present whose frame waited for nothing
takes its room of DXGI's object as it is made (`CountedRoom::on_present`), since the object counts no
further than its most: what a window covered for long left untaken would be lost to it. An X11 frame a
window manager waits for as it resizes the window starts at once too, since it is drawn for a chain of
the new size. A frame that goes to a raster thread presents later than it ends on the owner thread, so
it holds the room it started with until then (`SurfaceTarget::frame_sent_notify`): counted at
its present alone, two frames would start on the room of one and an animating window would draw them in
pairs. A frame settled without a present gives the room back (`frames_settled_notify`). Both name the
frame by its stamp, since the thread also presents what ends none. One such present is a tick of an
animation (ADR-0439 §3), and it takes no room the window's next frame needs
(`SurfaceTarget::tick_has_room`): while a frame waits, is drawn or is on its way the thread draws no
tick, since that frame shows the animation too, and sooner without a tick before it in the chain. A frame
that started longer ago than a tick lasts has missed its refresh, and one that waits and did not ask for
room for two ticks belongs to a thread that is busy: the ticks go on in its place, or the animation would
stop with the owner. A tick refused is asked for again within its refresh (ADR-0439 §3). A step of a resize
that waits for the display (ADR-0523 §4) holds the ticks back in the same way. A tick holds the room it got
until its present, as a frame does, or gives it back (`tick_settled_notify`). Of a chain that is gone nothing
is waited for: a present it left uncompleted takes no room of the next one.

§3. **What a Win32 window has to paint stays the system's to keep**, as its invalid region: every loop
on the thread asks for it there. The main loop hides a paint without room (`ValidateRect`) while it asks
for its next message, to be handed what is behind the paint, and while it sleeps, with the window's
signal beside its messages. It gives the paint back (`InvalidateRect`) as each ends, and the owner's
window procedures give back every hidden one before they run code of the application's
(`room::release_held_paints`), so none runs with a paint hidden. Where another loop dispatches the paint (a move, a menu, a message box), the window's procedure
waits for room itself and handles the messages other threads send meanwhile. After 50 ms it returns
with the paint still pending, and that loop takes its input before it asks again. A step of a live
resize waits once more, until the display shows its frame
([ADR-0523](ADR-0523-a-live-resize-on-windows-draws-a-size-before-the-window-takes-it.md) §4).

§4. **A hold has an end.** A frame waits at most a grace of one second, doubled up to eight for each
one in a row that went ahead unanswered. It then starts without room. What its present lacks on
Win32 is taken later, when the chain has it to spare: were it owed at once, a chain that lost a
signal would hold back every later frame by a grace.

§5. **A wake deadline sleeps with the windows.** The loop serves a deadline by asking its windows for
a frame, so it wakes for one no earlier than some window can start it (`frame_hold::deadline_wake`).
A window that asked for no frame can start one at any time, whatever its chain holds: by then the
presents before may have left it, and no signal the loop waits on would say so.

### Consequences

- Good, because nothing inside a frame waits for the screen on a window the host paces: the tree is
  built from the input read once the chain has room, about one refresh later than before.
- Good, because the owner thread sleeps in its loop, where input, a wake and every other window end
  the sleep; an animating window no longer takes frames from the one beside it.
- Good, because an X11 window the server does not draw costs a frame a grace and holds nobody.
- Good, because no thread, timer or refresh rate is involved, so displays of different rates each pace
  their own windows.
- Bad, because Win32's loop validates and invalidates a paint around each look for a message and each
  sleep while a window waits, up to four calls a turn, and gives back the whole window for the part that
  was invalid; a frame draws the whole window anyway.
- Bad, because the count of DXGI's room depends on `CompareObjectHandles` to tell a resized chain,
  which keeps its semaphore, from a new one.
- Neutral, because the depth stays the application's `FrameLatency`: a frame that starts late in the
  refresh still needs the second image of `Balanced` to keep the cadence.

### Confirmation

- `flui-native`'s `x11_presented::a_frame_starts_once_the_swap_chain_has_room_for_it` and
  `x11_presented::a_moving_deadline_sleeps_while_a_frame_waits_for_its_chain`, on a real X server; the
  count in `window::linux::x11::presented::tests::a_chain_has_room_until_it_holds_its_presents` and
  `a_chain_has_the_room_of_its_own_presents`.
- `window::windows::frame_tests`, on real windows with a semaphore in place of the chain's object:
  `the_loop_holds_a_paint_back_for_its_swap_chain`,
  `a_loop_of_the_applications_paints_what_was_held_back`,
  `a_full_chain_leaves_another_loop_its_input`,
  `a_live_resize_waits_for_its_chain_in_its_own_message`,
  `a_minimized_window_waits_for_no_room`, `no_other_code_runs_while_the_loop_hides_a_paint`,
  `a_deadline_is_met_after_the_present_before_it_left` and
  `a_moving_deadline_sleeps_while_the_window_waits_for_its_chain`.
- `owner::windows::room::tests`, `a_chain_set_to_hold_fewer_presents_gives_no_more_room_than_that`
  among them, `owner::counted_room::tests` and `owner::frame_hold::tests`: the count, the grace and the wake
  deadline.
- `flui-engine`'s `gpu_context::tests::swap_chains::each_swap_chain_is_told_of_before_its_first_present`.
- Owed on devices: a DX12 window on Windows (alone, two animating, in a resize, minimized) and an X11
  window on Mesa and on NVIDIA; their rows are in
  [`platform-parity.toml`](../../crates/flui-native/platform-parity.toml).

## Pros and cons of the options

### 1. The host holds the frame until the chain has room

- Good, because Microsoft asks for this order: "For every frame it renders, the app should wait on
  this handle before starting any rendering operations."
- Good, because the wait is one more thing the loop's one sleep ends on.
- Bad, because the host has to follow a counter the presenter's API owns (§1).

### 2. The raster executor on its thread

- Good, because encoding, submission and pipeline builds leave the owner thread too.
- Bad, because the wait stays: one thread presents every window in turn, so a window that waits delays
  the others, and the frame it presents was still built a refresh too early.
- Bad, because each platform's placement needs a run on that platform that meets the budget (ADR-0305
  §10).

### 3. A thread that waits for the refresh

- Good, because a frame starts right after the refresh whatever the chain says.
- Bad, because it waits for one display: Chromium's waits for the primary monitor, and a window on a
  faster one follows it.
- Bad, because a refresh does not say that the chain has room, so a frame may still block in its
  acquire; both waits return early when the display sleeps, and both fall back to a sleep of one
  period.
- Bad, because X11 has no such wait outside the extension option 1 reads.

### 4. `Mailbox` and a timer

- Good, because no present waits.
- Bad, because the timer's period and phase are guesses: a frame is dropped or shown twice whenever
  they drift from the display's.
- Bad, because it draws frames nobody sees.

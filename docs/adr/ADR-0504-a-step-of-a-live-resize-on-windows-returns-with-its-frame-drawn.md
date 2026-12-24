# ADR-0504: A step of a live resize on Windows returns with its frame drawn

- **Status:** Superseded (2026-12-24)
- **Date:** 2026-12-23
- **Superseded-by:** [ADR-0523](ADR-0523-a-live-resize-on-windows-draws-a-size-before-the-window-takes-it.md)
  in full: a step is drawn in the message that proposes its size, and §2 stands there as §3.
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §5 (the frames a slot may have in flight), §9 (what an owner waits for) and §10 (which host draws on
  a raster thread), [ADR-0495](ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md)
  §3 (a resize step waits for its swap chain's room in its own message),
  [ADR-0500](ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md) §5 (a step ends with its frame
  on the screen),
  [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  (what a frame request carries)
- **Sources:** Microsoft, [`WM_SIZE`](https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-size),
  [`WM_NCCALCSIZE`](https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-nccalcsize) and
  [`DwmFlush`](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmflush);
  Flutter 3.50.4, [`flutter_windows_view.cc`](https://github.com/flutter/flutter/blob/3.50.4/engine/src/flutter/shell/platform/windows/flutter_windows_view.cc)
  lines 29 and 208 to 261;
  [`noflicker_directx_window`](https://github.com/bigfatbrowncat/noflicker_directx_window)

## Context and problem statement

While the user drags an edge, Win32 runs a loop of its own and gives the window each size inside
`WM_SIZE`, which it sends "after its size has changed". It asks nobody whether the content of that size
is ready: from then on the desktop shows the window of the new size with what it presented last, until
the frame of that size is presented. Wayland and X11 have a word for it (a configure is acknowledged
with the buffer drawn for it, `_NET_WM_SYNC_REQUEST` is answered on the present), Win32 has none.

A host that draws on the owner thread keeps the two at most a step apart for free: the frame is
presented before `WM_SIZE` returns, and the drag gives no further size until it does. On a raster thread
the owner only sends the frame, so the message returns first, the drag goes on, and the content falls
behind by as many sizes as the raster thread is late.

How does a window whose frames another thread draws keep its content by its size through a live resize?

## Decision drivers

- The content is drawn for the size the window has, or for the step before it.
- The drag stands still while the owner waits, so the wait has a bound, and a slow driver costs a late
  frame, not a frozen desktop.
- What each frame gains from the raster thread outside a resize stays.
- One rule for every handler, held where the frame is dispatched, not in each window's code.

## Considered options

1. The host says which frame is a resize step, and the runner returns from it with the frame settled,
   within a bound.
2. Do not wait: the content follows when it is drawn.
3. Move the window to the owner thread for the length of the drag.
4. The host waits for the present itself, by the notices each frame gives its surface target.
5. Draw and present the next size inside `WM_NCCALCSIZE`, before the window takes it.

## Decision

Chosen option: 1, because it costs only the frames of a drag, keeps the placement fixed, and leaves the
wait to the side that knows whether a frame was sent at all.

§1. **The request says so.** `flui_platform::FrameRequest::resize_step` is set by the Win32 host for the
frame it asks for inside `WM_SIZE` while the user moves an edge, and by no other host. Its handler
answers once the frame is presented, or once its bound ran out. A step does not end with its frame
presented where its swap chain has no room for 50 ms (ADR-0495 §3: the paint after it draws the frame)
and where it arrives inside a frame of its own window, which runs it later.

§2. **The runner waits twice, each at most 100 ms.** Before the turn it waits for the frames the window
has in flight, since a window at its limit would skip this one (ADR-0305 §5); after it, for the frame of
the step. The second wait is left out where the first ran out, so a raster thread that hangs costs a
step one bound. The message that brings the size never holds the drag for more than 250 ms, the waits
for room and for the screen included: they share 50 ms (ADR-0500 §5), and a frame still on its way is
not on the screen. The one before it, which proposes the size, waits for the screen 50 ms at most. Both
go through `ExecutorHandle::await_frames`, which reads the slot's record, so a step that drew nothing
waits for nothing, and which serves the messages other threads send the window meanwhile, as an attach
does (`flui_platform::OwnerWait`): DXGI sends them from the thread that resizes the swap chain. A late
frame is no failure: it is presented when it is drawn, and settles by the executor's wake as any other
does.

### Consequences

- Good, because the content is never more than a step behind its window, drawn on either thread.
- Good, because a frame outside a drag never waits.
- Bad, because a step holds the owner for the raster thread's share of the frame too, as it did inline:
  the raster thread shortens no resize.
- Bad, because the step stays visible where its frame takes longer than a refresh: the window has its
  size a refresh before its content does.
- Neutral, because the bound is the one Flutter ships on Windows (`kWindowResizeTimeout`).

### Confirmation

- `flui-native`'s `window::windows::frame_tests::a_live_resize_waits_for_its_chain_in_its_own_message`:
  the frame of a step says so, and the paint after it does not.
- `flui-app`'s `a_resize_step_returns_with_its_frame_drawn`: on a raster thread, over a window whose
  frames take a while.
- `flui-engine`'s `raster_thread::the_owner_waits_for_its_frames_no_longer_than_it_says`.
- The drag of ADR-0500's Confirmation, on the raster thread: 825 frames composed, none without content,
  one a step off.
- A drag on a real desktop: the row `frames-drawn-on-a-raster-thread` of
  [`platform-parity.toml`](../../crates/flui-native/platform-parity.toml).

## Pros and cons of the options

### 1. The host names the step, the runner waits

- Good, because the runner sees the turn's outcome: a window that owed no frame returns at once.
- Bad, because the platform contract gains a field only one host sets.

### 2. No wait

- Good, because `WM_SIZE` returns as soon as the frame is built.
- Bad, because the drag outruns the raster thread, and the gap at the moving edge grows with each frame
  that takes longer than a step: Flutter waits here for that reason.

### 3. The owner thread draws during the drag

- Good, because no wait is needed.
- Bad, because the raster thread holds the one GPU context of every window (ADR-0305 §1), so moving one
  window moves all of them, twice a drag.

### 4. The host waits for the present

- Good, because the runner stays out of it: `frame_sent_notify`, the notice of the present and
  `frames_settled_notify` tell the host all it needs.
- Bad, because the host would keep a second wait beside `await_frames`, with the raster thread's death
  and its messages to serve in both.

### 5. The next size is drawn before the window takes it

- Good, because it closes the gap of a step where the desktop composes in between, and
  `noflicker_directx_window` shows it on a DirectComposition swap chain.
- Bad, because it is not enough alone and not needed beside the wait for the display. In a run of the drag
  of ADR-0500's Confirmation the content was a step off in 41 % of the composed frames without it and in
  11 % with it; with the wait of ADR-0500 §5 in its place, in 1 of 825.
- Bad, because `WM_NCCALCSIZE` proposes a size that a later message may change, and layout and
  application code would run inside a message that has to answer a rectangle.

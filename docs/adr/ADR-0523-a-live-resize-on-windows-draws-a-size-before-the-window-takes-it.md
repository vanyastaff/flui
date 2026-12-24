# ADR-0523: A live resize on Windows draws a size before the window takes it, and presents it well before a refresh

- **Status:** Accepted (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0504](ADR-0504-a-step-of-a-live-resize-on-windows-returns-with-its-frame-drawn.md) in
  full (a step is drawn in the message that proposes its size; its §2 stands here as §3) and
  [ADR-0500](ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md) §5 only (stated here as §4)
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §5 (the frames a slot may have in flight), §9 (what an owner waits for) and §10 (which host draws on
  a raster thread), [ADR-0495](ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md)
  §2 (a chain's room) and §3 (a resize step waits for it in its own message),
  [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  (what a frame request carries)
- **Sources:** Microsoft, [`WM_SIZING`](https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-sizing),
  [`WM_SIZE`](https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-size),
  [`DwmGetCompositionTimingInfo`](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmgetcompositiontiminginfo)
  [`IDCompositionDevice::Commit`](https://learn.microsoft.com/en-us/windows/win32/api/dcomp/nf-dcomp-idcompositiondevice-commit),
  [`IPresentationManager::SetTargetTime`](https://learn.microsoft.com/en-us/windows/win32/api/presentation/nf-presentation-ipresentationmanager-settargettime)
  and the [composition swapchain](https://learn.microsoft.com/en-us/windows/win32/comp_swapchain/comp-swapchain);
  Microsoft for Go, [High-resolution timers on Windows](https://devblogs.microsoft.com/go/high-resolution-timers-windows/);
  Flutter 3.50.4, [`flutter_windows_view.cc`](https://github.com/flutter/flutter/blob/3.50.4/engine/src/flutter/shell/platform/windows/flutter_windows_view.cc)
  lines 29 and 208 to 261;
  [`noflicker_directx_window`](https://github.com/bigfatbrowncat/noflicker_directx_window)

## Context and problem statement

While the user drags an edge, Win32 runs a loop of its own: `WM_SIZING` proposes a rectangle, the
window takes it, and `WM_SIZE` says that it has. Win32 has no word for a size and its content
together, as Wayland has in the configure a buffer acknowledges and X11 in `_NET_WM_SYNC_REQUEST`:
at each refresh the desktop shows the window at the size it has with the content it presented last.

A frame drawn in `WM_SIZE` therefore reaches the screen beside its size only where the desktop refreshes
after both. At 100 Hz it did in all but one of 825 frames. At 144 Hz the refresh fell between them in
9.5 % of the frames the desktop composed, nearly all with content one size behind the edge the user holds.

How does a window show each size of a live resize with the content drawn for it, at any refresh rate?

## Decision drivers

- No frame of the desktop shows a window with the content of another size.
- The drag stands still while the owner thread waits, so every wait has a bound, and a slow driver or
  a silent display costs a late frame, not a frozen desktop.
- Which thread draws makes no difference to what is seen, and what a frame gains from the raster thread
  outside a resize stays.
- The system's own loop stays: snapping, the outline drag, keyboard sizing and the shadow are the user's.
- One rule at the seam, for every handler and executor.

## Considered options

1. Draw the size `WM_SIZING` proposes, present it at least 3 ms before a refresh, and let the window
   take the size right after.
2. Draw in `WM_SIZE` and return once the display shows the frame.
3. Option 1 without regard for the refresh.
4. Option 1, aimed at the beginning of the compositor's own frame instead of a refresh.
5. Draw inside `WM_NCCALCSIZE`.
6. Move the window for the length of the drag into one of FLUI's own, as large as the display, that
   clips the content to the size with DirectComposition: size and content change in one commit.
7. Option 1 with the present given the time to be shown at, by the composition swapchain of Windows 11
   (`IPresentationManager::SetTargetTime`), in place of a wait.

## Decision

Chosen option: 1, because it is the only one that keeps the system's loop and showed no more than one
frame of another size in each drag of about 1000.

§1. **A size is drawn before the window takes it.** In `WM_SIZING` of a move or resize loop the Win32 host
waits until what the window drew before is on the screen, then has the frame of the proposed size drawn
and presented, and returns. Whoever reads the window meanwhile reads it at the proposed rectangle: its
state, its metrics and the frame agree. `WM_SIZE` with that size draws nothing.

What the window will not take is not drawn. A proposal is held to the application's steps, proportion and
limits and to the system's least size together before it is drawn, so the window takes it as it is. Where
the user has the desktop show an outline while a window is dragged (`SPI_GETDRAGFULLWINDOWS`, asked as each
drag starts), the drag draws nothing ahead. A program that answers `WM_WINDOWPOSCHANGING` is known only by
what it does: after a proposal the window did not take, or took as another size, the rest of that drag draws
each size in `WM_SIZE`, once the window has it, and the window is told and drawn at its own size again. The
size a drag proposed last and never gave ends with the drag in the same way. `resize_step::NextSize` holds these
states, so no message handler keeps a flag of its own.

§2. **The frame is shown with its size.** `SurfaceTarget::before_shown` is called by the thread that
presents, right before the present, or right before the window shows the layer of a first present
(ADR-0500 §2). For a frame of §1 the host waits there until the GPU has drawn it, 100 ms at most, and until a
present has time before the next refresh: at least 3 ms before one, and at least 1 ms after one. A frame that
comes later than that waits for the refresh to pass, so for 4 ms at most. The two take no more than five and two
eighths of a refresh, which is less from 208 and 250 Hz on: some of each refresh is left to present in, or
every step would wait for the next one. For any other frame, and on every other host, the call returns at once.

The refreshes are those of the window's display, by the statistics of its swap chain or of the one before
(ADR-0514). Where they told of none for 250 ms, as at the first step of a drag, the desktop's own clock stands
in, which counts one display.

The wait is no part of what the frame took, so a frame it holds back is not measured (ADR-0514 §3): the
frames after the drag start as late as before it.

The two times are the desktop's, not the display's: a window's new size reaches the screen at a refresh
about 1 ms later at the earliest, a present nearly 3 ms later. The window takes its size within about
1 ms after the present, so a present 3 ms before a refresh leaves room for both.

§3. **The request says so, and the runner returns with the frame drawn.** `FrameRequest::resize_step` is set by
the Win32 host for the frame of §1 and for one it draws in the `WM_SIZE` of a drag, and by no other host. The
runner waits twice, each at most 100 ms: before the turn for the frames the window has in flight, since a
window at its limit would skip this one (ADR-0305 §5), and after it for the frame itself. The second wait
is left out where the first ran out, so a raster thread that hangs costs a step one bound. Both go through
`ExecutorHandle::await_frames`, which reads the slot's record, so a step that drew nothing waits for
nothing, and which serves the messages other threads send the window meanwhile
(`flui_platform::OwnerWait`): DXGI sends them from the thread that resizes the swap chain. A late frame is no
failure: it is presented when it is drawn, and waits for no refresh unless that wait had begun.

§4. **A step ends with its frame on the screen.** The host returns from the `WM_SIZE` of a move or resize
loop once every present left the chain, by the count of its room (ADR-0495 §2). The loop then asks for
the pointer's newest place right after a refresh, and the frame of that size has the whole refresh to be
drawn in. The steps of a drag come at the display's rate and no faster, and the raster thread draws no tick of
an animation meanwhile, or the chain would never be empty.

A chain may never answer, as one that lost a signal. Each wait for the display is 50 ms at most, and after
one in vain the next step goes without, after another the next three, and so on to 63, until the chain
answers or another takes its place.

§5. **No message holds the drag for long.** `WM_SIZING` waits at most 50 ms for the display, as long for
room and 200 ms for the renderer. `WM_SIZE` waits 50 ms where its frame is drawn, and where it is not
50 ms for room and the display together and 200 ms for the renderer. Of a frame of §1 the thread that presents
waits at most 100 ms for the GPU and 4 ms for the refresh, and draws no other window meanwhile. The first frame of
a swap chain is waited for until the GPU has drawn it, as at any other time (ADR-0500 §2): its layer shown
before is an empty window.

### Consequences

- Good, because a size and its content are shown together at 144 Hz, where it was measured. The rule leaves
  more time at a lower rate, where option 2 failed less too.
- Good, because a frame outside a drag never waits, and pays one virtual call.
- Bad, because a drag gives fewer sizes: a frame drawn later than 3 ms before a refresh is shown one
  refresh later. At 144 Hz the page of the runs below took 106 sizes a second where it took 120, and the
  list of 10 000 rows 88 where it took 120, a step of 11.6 ms in place of 6.1. As many frames reach the screen.
- Bad, because the owner thread waits for the GPU and the display at each step of a drag, and on the raster
  thread the frames of other windows wait with it.
- Bad, because the wait is a sleep, which ends about half a millisecond late with the timer of high resolution,
  and as much as a tick of 15.6 ms late before Windows 10 1803, which has none: a step is then shown a refresh or
  two later.
- Bad, because the application is told a size a moment before the window has it. A program that asks
  Win32 itself reads the size before.
- Bad, because from 208 Hz on the frame gets less than the 3 ms a present needs at 144 Hz, and above 330 Hz
  a whole refresh is shorter than that, so a size may still be shown a refresh before its content there. The time
  to present in is an eighth of such a refresh, less than a sleep may end late. No such display was measured.
- Neutral, because a window that changes its size once, by a command, a snap or a maximize, does as before.

### Confirmation

- `window::windows::resize_step`'s tests, on every host: when a frame may be shown at 144, 240, 360 and
  500 Hz and beside a silent display, whose refreshes count, and which sizes a drag draws ahead;
  `window::windows::sizing`'s: what a drag proposes is within the limits of both sides.
- `window::windows::frame_tests`, on Windows: `a_size_is_drawn_before_the_window_takes_it`,
  `a_frame_before_its_size_is_not_presented_right_after_a_refresh`,
  `a_size_the_window_does_not_take_is_drawn_ahead_once`,
  `a_drag_that_shows_an_outline_is_drawn_when_it_ends`,
  `a_proportion_at_the_least_size_is_drawn_ahead_too`,
  `a_live_resize_waits_for_its_chain_in_its_own_message` (a size nobody proposed),
  `a_step_of_a_live_resize_ends_with_its_frame_shown` and
  `a_display_that_does_not_answer_holds_no_two_steps_in_a_row`; `owner::counted_room`,
  `owner::frame_hold` and `owner::windows::room` hold the count, the end of the waits, the display's
  refreshes over a new chain and that a frame held back is not measured.
- `flui-engine`'s `layered_chain_tests::a_host_hears_of_a_frame_right_before_it_is_seen` and
  `raster_thread::the_owner_waits_for_its_frames_no_longer_than_it_says`; `flui-app`'s
  `a_resize_step_returns_with_its_frame_drawn`.
- Drags of 7 seconds on Windows 11 (i9-13900K, RTX 3070 Ti, 3440 by 1440 at 144 Hz, 2026-12-24), each
  frame the desktop composed read with Desktop Duplication. "Of another size" is a composed frame whose
  content is of another size than its window; no frame was without content. The rule as built, against the
  one of ADR-0504, two drags each:

  | Content | What draws | Frames composed | Of another size | Sizes |
  |---|---|---|---|---|
  | A page | This rule | 998 and 992 | none | 748 and 732 |
  | A page | ADR-0504 | 970 and 965 | 10.4 % and 10.7 % | 843 and 833 |
  | A list of 10 000 rows | This rule | 966 and 984 | none and 1 frame | 561 and 613 |
  | A list of 10 000 rows | ADR-0504 | 965 and 971 | 15.3 % and 10.9 % | 792 and 839 |

  The page in a build with the two times as a setting, from which they were chosen:

  | What draws | Frames composed | Of another size | Sizes |
  |---|---|---|---|
  | Option 2 | 969 | 9.5 % | 848 |
  | Option 3 | 969 | 27.6 % | 888 |
  | 1 ms before a refresh, 0.5 ms after | 977 | 16.1 % | 876 |
  | 2 ms before, 1 ms after | 986 | 2.3 % | 851 |
  | 3 ms before, 1 ms after, twice | 990 and 990 | 1 and 0 frames | 735 and 719 |
  | 4 ms before, 1 ms after | 997 | 1 frame | 517 |

- A drag with the mouse, a second display of another scale and rate, another vendor's GPU: the row
  `live-resize-without-jitter` of [`platform-parity.toml`](../../crates/flui-native/platform-parity.toml).

## Pros and cons of the options

### 1. Drawn ahead, presented 3 ms before a refresh

- Good, because it needs what every supported Windows has: two messages and the time of the next refresh.
- Bad, because the times are measured, not promised by Windows. A machine that needs longer shows what
  option 2 shows, a size a refresh before its content.
- Bad, because a program may change the size after it was drawn, and one frame is then thrown away.

### 2. Drawn in `WM_SIZE`

- Good, because the window's size is a fact when the frame is drawn, and no state of a coming size is
  needed.
- Bad, because the window has its size 2 to 4 ms before its content at each step, and one refresh in ten
  falls between them at 144 Hz.

### 3. Drawn ahead, presented at once

- Good, because no step waits for a refresh.
- Bad, because the desktop takes a present and a size at different times before a refresh, so it finds one
  without the other more often than in option 2.

### 4. Aimed at the compositor's frame

- Good, because it would follow the desktop where its own work takes longer.
- Bad, because it is not what decides: of 842 frames of another size 2 had a compositor's frame begin
  between the present and the size. Its beginning moves by 5 ms against the refresh.
- Bad, because its clock (`DCompositionWaitForCompositorClock`) needs Windows 11, and its statistics
  answer 4 to 8 ms after the frame they tell of.

### 5. Drawn in `WM_NCCALCSIZE`

- Good, because it also comes for sizes no drag proposes, and `noflicker_directx_window` shows it.
- Bad, because layout and the application's code would run in a message that has to answer a rectangle,
  inside `SetWindowPos`, where the application's own calls on the window nest.

### 6. A window of FLUI's own for the drag

- Good, because DirectComposition changes the clip and the content in one commit: no refresh falls between
  them, at any rate and with no wait.
- Bad, because the shadow, the rounded corners, snapping, the drag's keyboard and the windows below are
  the system's work on the window it sizes. FLUI would draw or lose each, and hand the window back at the end
  of the drag with the same problem once.
- It is where to look again for a window that draws its own frame and shadow already.

### 7. A present with a time

- Good, because the thread that presents is free at once, and the system aims the present itself.
- Bad, because the window's size takes no such time: `SetWindowPos` still has to fall into the right refresh,
  which is the wait of option 1 on the owner thread.
- Bad, because it needs Windows 11 (build 22000) and buffers of its own in place of a DXGI swap chain, which
  wgpu does not make, beside option 1 for every Windows before.

## More information

The time before a refresh at which each present and size of these runs came, against the refresh it was
shown at: a size 750 µs before a refresh was shown at it in 96 % of the steps and one 1.25 ms before in all; a
present 2.25 to 2.75 ms before in 95 %, one earlier in 99.8 %. The refresh of a captured frame was fitted from
the frames, not read. A run on a machine whose desktop needs longer than these two times is the reason to
measure them there and make them a part of what the host learns of its display.

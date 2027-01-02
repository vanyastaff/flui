# ADR-0500: A window shows a swap chain once it holds a finished frame, and the slot never resizes a shown one

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §2's "The executor makes no surface either" only: a slot makes the surfaces on its window's layers.
- **Superseded-by:** [ADR-0523](ADR-0523-a-live-resize-on-windows-draws-a-size-before-the-window-takes-it.md)
  for §5 only: a step of a drag is drawn before the window takes its size, and still ends with its frame
  on the screen.
- **Related:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  §2 and §5 (the owner makes a window's surface, the slot configures it),
  [ADR-0063](ADR-0063-the-renderer-owns-its-surface-target.md)
  (a surface and what it is made on are one lease),
  [ADR-0462](ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md)
  (a mode change configures too),
  [ADR-0495](ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md)
  §1 (the host hears of each new chain) and §3 (a resize step waits for room in its own message),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §3 (no new `unsafe impl Send`)
- **Sources:** wgpu-hal 31.0.1, `src/dx12/mod.rs:1130-1180`; Chromium at `913eaefa`,
  [`ui/gl/swap_chain_presenter.cc:1586-1667`](https://chromium.googlesource.com/chromium/src/+/913eaefa55beab765aa1d99da170db474d8c63ca/ui/gl/swap_chain_presenter.cc);
  Microsoft, [`IDXGISwapChain::ResizeBuffers`](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-idxgiswapchain-resizebuffers),
  [`DCompositionCreateSurfaceHandle`](https://learn.microsoft.com/en-us/windows/win32/api/dcomp/nf-dcomp-dcompositioncreatesurfacehandle),
  [DirectComposition architecture](https://learn.microsoft.com/en-us/windows/win32/directcomp/architecture-and-components)

## Context and problem statement

wgpu gives a DX12 window one swap chain on a DirectComposition visual and changes its size with
`ResizeBuffers`. That call discards every buffer, the one on the screen included, and the visual has
nothing to show until the next present. A drag of the window's edge resizes the chain at every step, so
the desktop shows through the window again and again.

Every frame the desktop composed was read with Desktop Duplication on Windows 11 (i9-13900K, RTX 3070
Ti, 3440 by 1440 at 100 Hz, 2026-12-23) while a script dragged a window's edge for 7 seconds:

| What draws | Frames composed | Without content |
|---|---|---|
| A scrolling list of `gui_bench`, as on `main` | 763 | 19.0 % |
| A plain page with a band at two edges, as on `main` | 700 | 18.1 % |
| The same, each frame drawn before the window takes its size | 752 | 19.1 % |
| The same on the owner thread instead of a raster thread | 739 | 17.5 % |
| The same with a swap chain on the `HWND` | 714 | 0 |
| The same with a chain larger than the window, resized only when it runs out | 827 | 0 |

A frame without content is white: the window's own GDI surface, which nothing paints. So neither the
thread that draws nor the moment it draws at is the cause, only the call that discards the buffers.

How does a window change the size of its swap chain without a moment in which it shows nothing, and
without a stretched frame?

## Decision drivers

- No composition of the screen may show the window without its content, or with it scaled.
- A drag changes the size at up to the display's rate, and a step has a few milliseconds.
- Every configure does the same as a resize: another present mode, latency, colour space or device.
- The engine draws through wgpu, whose surface owns its swap chain; what wgpu does not offer is
  reached through its public escapes, not a fork.
- The rule sits where every host and executor passes, inline and on a raster thread.
- A window at rest pays for nothing: no larger buffers, no copy.

## Considered options

1. Each new swap chain on a composition layer of its own, which the window shows once the chain
   holds a finished frame; while the size keeps changing the chain is made with room, so most steps
   make none.
2. One swap chain with room and `IDXGISwapChain2::SetSourceSize`, resized in place when the room runs
   out.
3. One swap chain on the `HWND` with `DXGI_SCALING_NONE`.
4. One swap chain as large as the display, never resized.
5. `ResizeBuffers`, then `DwmFlush` or a second present before the window takes its size.
6. The composition swapchain API (`IPresentationManager`), whose buffers are the application's and may
   be of any size at each present.

## Decision

Chosen option: 1. It is the only one of those wgpu can carry in which the empty state does not exist:
the window never refers to a chain without a frame, whatever made the chain.

§1. **A host that composes its window of layers says so.** `flui-platform` has the seam, and a host
without layers keeps the default:

```rust
pub trait SurfaceTarget {
    fn layers(&self) -> Option<Box<dyn SurfaceLayers>> { None }
}

pub trait SurfaceLayers: Send {
    /// A layer the window does not show yet, and what its swap chain is made on.
    fn add(&mut self) -> Option<CompositionSurface>;
    /// The window shows `layer`, one of its own, and no longer the one before, in one step.
    fn show(&mut self, layer: &CompositionSurface) -> bool;
}
```

`CompositionSurface` owns a DirectComposition surface handle on Windows and has no value elsewhere, so the
engine's code for layers is unreachable there by type. The Win32 host keeps the window's visual tree
on a thread of its own: its COM interfaces are not `Send`, the slot that holds the layers is, and the
thread sleeps but for the moment a layer is shown or a frame moves a native view, whose visuals are in the
same tree ([ADR-0577](ADR-0577-a-native-view-lies-under-the-windows-surface-and-shows-through-a-hole-the-frame-cuts-for-it.md) §4).

§2. **A configure on layers is a new surface on a new layer.** `WindowSlot` holds the surface it
presents through and, until the first present through it, the one the window shows. After that present
the slot waits for the GPU, has the window show the layer the frame is on and drops the surface before.
A surface replaced before its first present was never shown and is dropped at once.

The wait is on the thread that presents, for all the work the device was given, and has no bound but
the one Windows sets a hung GPU. It is no new cost: before `ResizeBuffers` wgpu waited for the same work,
and at every step. Chromium waits so with a new video chain, or "there still may be a black flicker when
presenting expensive content (e.g. 4k video)". Before it waits it presents the first frame into every buffer
of the chain, since DirectComposition "can display black for a swap chain between the first and second time
it's presented to". The slot presents once: over 7 seconds of a dragged list no composed frame of 824
was empty so, and none of 827 with two presents.

The rule is for the configures the slot asks for. An acquisition that answers `Outdated`, `Lost`,
`Suboptimal` or `Validation` configures the surface it was asked of, in place, on layers too. Of a
configured surface wgpu's DX12 backend gives none of these answers while its device lives.

§3. **A chain made while the size keeps changing has room.** A window is at rest until its size
changes, and again once it made 30 presents at one size. The first size after a rest gets a chain of
exactly that size: a window maximized, restored or snapped changes its size once. A size that follows
sooner gets a chain a quarter larger on each side, rounded up to 64 pixels. A size the chain holds
configures nothing, unless the chain has more than twice the pixels one made for that size would have. The
frame goes to the chain's top left corner, and the blit runs its last column and row on into the room,
so a window a step ahead of its content shows the content's edge carried on and not the desktop. The
first frame after the change is over goes to a chain made anew at the window's size.

The surface made on the window itself is kept beside the layers and never configured: wgpu reads a
display's HDR range through it, and tells none for a surface on a layer.

§4. **What refuses falls back.** Where the host gives no layer or wgpu makes no surface on it, the
chain changes its size in place, as before this record. Where the window system does not show a layer,
the slot drops the layers and presents on the window itself from then on; the frame nobody saw is
`NotShown`, so it is drawn again. Where the window takes no chain either, the slot is released, its owner
makes another surface, and the slot presents that one on the window too.

§5. **A step of a drag ends with its frame on the screen.** `ResizeBuffers` also threw away the
presents that waited in the chain, so the frame of a step was the next one shown. A chain that stays
keeps them, and at the depth of `Balanced` the content came two refreshes after the window's edge. The
Win32 host therefore returns from the `WM_SIZE` of a move or resize loop once every present left the
chain, by the count of its room (ADR-0495 §2). The loop then asks for the pointer's newest place right
after a refresh, and the frame of that size has the whole refresh to be drawn in, so the compositor finds
both at once. A frame drawn between two steps, or before the first, is waited for in `WM_SIZING`, before
the window takes the size. The steps of a drag come at the display's rate and no faster.

Each of the two messages waits 50 ms at most, for room and for the display together. A chain may never
answer, as one that lost a signal: after a wait in vain the next step goes without, after another the next
three, and so on to 63, until the chain answers or another takes its place. What a step waits for is a
present made before it asks: a host that draws on a raster thread waits for the frame first (ADR-0504),
and that thread draws no tick of an animation meanwhile (ADR-0495 §2), or the chain would never be empty.

### Consequences

- Good, because the same path covers a resize, another present mode, latency, colour space and a rebuilt
  device.
- Good, because most steps of a drag configure nothing: a side that grows by half needs an exact chain
  at the first step, two with room and an exact one after the drag.
- Good, because the rule is in the slot: no host or executor can present around it.
- Good, because the content of a dragged window is behind its edge only where a frame takes longer than
  a refresh to draw, or a step finds the display silent.
- Bad, because the owner thread waits for the display at each step of a drag, for about half a refresh
  more than before.
- Bad, because two chains live for one frame at each change, and a chain made in a drag holds about 56 %
  more pixels than its window, 64 % at 800 by 600 and 95 % at 210 by 100. A window that
  shrinks holds up to twice the pixels of such a chain until the drag ends, and one that stops drawing
  right after a drag keeps its chain until it has drawn 31 frames.
- Bad, because the first step of a drag makes an exact chain that the second step throws away: the slot
  is not told whether a drag or a maximized window changes the size.
- Bad, because a frame in a chain with room is drawn to the retained target and copied, where one of
  the exact size may be drawn straight into the swap chain.
- Bad, because the engine gets one more `unsafe` call (a surface from a handle) and the Win32 host a
  thread for each window on DX12.
- Neutral, because a window on Vulkan or another backend on Windows, and every other system, does what
  it did.

### Confirmation

- `gpu_context::layered_chain_tests` over a scripted layer source: what the window shows lives until the
  first present of its replacement; sizes in a row drop what was never shown; the layer shown is the one
  the frame is on; a size in the room configures nothing; a window far smaller than its chain gets
  another; the exact chain after 30 presents; a new latency, mode and device take a layer; a released
  slot keeps none; each refusal.
- `retained_presentation_preserves_bytes_and_fallbacks` reads the run-on pixels back from a GPU, and
  `a_debug_overlay_marks_the_frame_in_the_corner_of_a_larger_target` the overlay's.
- `window::windows::frame_tests::a_step_of_a_live_resize_ends_with_its_frame_shown`: a step returns with
  its frame shown, though the chain has room for another, and the next size waits for a frame drawn
  between. `a_display_that_does_not_answer_holds_no_two_steps_in_a_row` holds the end of the wait there,
  `owner::counted_room`'s `a_chain_is_empty_once_every_present_left_it` and `owner::frame_hold`'s
  `steps_the_display_does_not_answer_wait_less_and_less` the count and the steps that go without, and
  `owner::windows::room`'s `a_display_that_answers_is_waited_for_again` what starts them over.
- No test on wgpu's no-op backend sees the wait for the GPU: it is held by the run below.
- On the PC of the table above, drags of 7 seconds read the same way. "Of another size" is a composed
  frame whose content is smaller than its window or cut by it:

  | What is dragged | Frames composed | Without content | Of another size |
  |---|---|---|---|
  | The page with a band, as on `main` | 751 | 15.8 % | 43 %, by one step |
  | The same with this record but §5 | 840 | 0 | 99 %, by two steps |
  | The same with this record, twice | 851 and 765 | 0 | 0 |
  | The list, as on `main` | 700 | 21.7 % | not read |
  | The list with this record but §5 | 824 | 0 | not read |

  With §5 a step of the page takes 8.9 ms at the median, a refresh, where it took 4.9. One step in four of
  the list takes two refreshes, since its frame at a new size takes longer than one.

## Pros and cons of the options

### 1. A layer for each swap chain, with room while the size changes

- Good, because the window goes from one finished frame to the next in one commit.
- Good, because wgpu's public `SurfaceTargetUnsafe::SurfaceHandle` carries it.
- Bad, because each change that needs a chain creates one, about a millisecond, and waits for its first
  frame.

### 2. Room and `SetSourceSize`

- Good, because it is one chain, and a size within the room discards no buffer.
- Bad, because the room runs out while a window grows, and that step is the empty window again; so is
  every other configure.
- Bad, because wgpu makes the chain with `DXGI_SCALING_STRETCH`, so the compositor stretches the source
  area to the size of the whole chain: 1.5 times in the run above.

### 3. A swap chain on the `HWND`

- Good, because the window keeps its last frame.
- Bad, because wgpu 31 makes that chain with `DXGI_SCALING_STRETCH` and gives no way to
  `DXGI_SCALING_NONE`: a window a step ahead of its frame shows it scaled, and text and lines wobble.
- Bad, because such a chain has no premultiplied alpha, which a window's material needs (ADR-0469).

### 4. A chain as large as the display

- Good, because no size within the display configures.
- Bad, because each window at rest holds three buffers of the display's size, 59 MB at 3440 by 1440
  whatever the window's, and a second, larger display brings the resize back.
- Bad, because another mode, latency or colour space still empties the window.

### 5. Wait after the resize

- Good, because it is a few lines.
- Bad, because the buffers are gone before the wait begins: it moves the empty moment and does not
  remove it. `DwmFlush` also took a step of the run above from 9 to 17 ms.

### 6. The composition swapchain API

- Good, because no chain exists to be resized, and each present names its time and source rectangle.
- Bad, because it needs Windows 11 and buffers shared from D3D11, and wgpu presents through DXGI alone:
  the engine would own a second presenter beside wgpu's. It is where to look again once wgpu offers it.

## More information

DirectComposition states that its API is thread-safe and that any thread may call any method. An
`unsafe impl Send` over its interfaces would be sound on that word, and is not taken: ADR-0323 §3 lets
that list only shrink, and a thread that sleeps until a chain is replaced costs a window its start and a
stack.

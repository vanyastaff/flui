# ADR-0426: A frame an input asks for after a vsync tick passed idle runs at once

- **Status:** Proposed (2026-12-09)
- **Date:** 2026-12-09
- **Supersedes:** [ADR-0269](ADR-0269-the-choreographer-paces-android-frames.md) §2 for when a
  callback is posted and for the frame a turn's input asks for while none is posted, and
  [ADR-0268](ADR-0268-the-ios-display-link-paces-the-backgrounded-pump.md) for when the link
  pauses
- **Related:** [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  (what a frame request carries, and the clamp of a delivered vsync),
  [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)
  (production paced by the platform)
- **Sources:** `flutter/flutter@3.50.2`, cited inline

## Context and problem statement

Two hosts stop their vsync source while no frame is asked for and, on a request, wait for its
next tick: iOS pauses its `CADisplayLink` (`crates/flui-native/src/window/apple/ios.rs`,
`on_display_link`), and Android posts a choreographer callback only for a frame it owes and
blocks until it runs (ADR-0269 §2, `crates/flui-native/src/owner/android/looper.rs`). A touch on
an idle screen therefore waits up to one refresh before its frame starts. ADR-0269 named this
cost ("the first frame after idle waits up to one refresh for the callback"). iOS also ran a
frame inline for every input a handler took (`dispatch_request_frame` after
`default_prevented`), whether or not the link had a frame of its own on the way, so two frames
could aim at one refresh.

The other hosts start an idle window's frame on request: Win32 runs it at once, stamped from
DWM's composition timing (`window/windows/proc.rs`, `request_frame`); an idle Wayland window
delivers it at once (`window/linux/wayland/frame.rs`); macOS marks the view with
`setNeedsDisplay:` and AppKit draws it in its display pass (`window/apple/macos.rs`); the browser
runs `requestAnimationFrame` in the frame its input arrived in (`owner/web.rs`).

Flutter 3.50 runs the frame of a UIKit event at once when its display link is paused
(`flutter/flutter@3.50.2 engine/src/flutter/shell/platform/darwin/ios/framework/Source/vsync_waiter_ios.mm:63-86`,
the flag set around the pointer packet in `FlutterEngine.mm:432-445`). Its link pauses only on a
tick that found no frame awaited (`vsync_waiter_ios.mm:22-24`, `allowPauseAfterVsync = NO` at
:53), so a paused link means a whole refresh passed with no frame. Its frame's target is the
reading plus one period, an estimate. Android has no counterpart in Flutter.

When should a frame an input asks for start on iOS and Android?

## Decision drivers

- A touch on an idle screen is shown by the next refresh the frame can make, not one later.
- A frame request carries what the platform reports, never an invention (ADR-0347 decision 1).
- Two frames never aim at one refresh: a second frame queued behind the first is shown a refresh
  late and holds a buffer.
- An animation's frames stay paced by the platform's vsync (ADR-0353).
- The state that decides it is the vsync source's own, not a copy a frame path can miss.

## Considered options

1. **Keep waiting for the next tick.**
2. **Copy the last frame's start and the display period, and run at once when a period passed.**
3. **Stop the source only on a tick that finds no frame asked for; an input that finds it stopped
   runs its frame at once, stamped with the reading.**
4. **As option 3, stamped on the refresh grid** (the last tick plus whole periods).

## Decision

Chosen option: 3, because the source's own state says a whole refresh passed with no frame, so
the input's frame aims at a refresh no other frame holds, with no copy to keep in step and no
period to know.

1. **iOS.** A tick that finds no frame asked for pauses the link, and a tick that delivers a frame
   leaves it running. Input the view hands the window (touches, the trackpad, the Pencil's hover,
   a locked mouse) runs through `FluiView::with_input_frame`: when the link was paused before the
   input and the input asked for a frame, the frame runs at once with `frame_request_now()` and
   the link runs on, so its next tick serves a frame this one asked for or pauses it. Input UIKit
   delivers while another input is being handed over leaves the frame to the outer one, so one
   input frame runs for both. A handler that took the input asks for a frame through the window's
   frame demand (`request_input_frame`), never by running one.
   The frame a new size asks for runs at once too, inside the view's `layoutSubviews`, whatever the
   link does, and is presented in the transaction of that layout pass
   (`CAMetalLayer.presentsWithTransaction`, set for this frame alone), the one a rotation animates. A
   frame whose text waits for the system's sizes draws nothing and asks for another, so it runs again
   there until the layer has a drawable of the new size, at most eight times. In the first rotation
   after a launch those runs, left to the link's ticks, showed the new size up to half a second late,
   and the old frame stretched meanwhile.
2. **Android.** A delivered frame posts one more choreographer callback, so a choreographer with
   none posted passed a whole frame with nothing asked for. A turn that handed the window input
   (`process_input_events` answers whether it did) and finds none posted delivers the frame the
   input asked for in that turn, with `frame_request_now()`; otherwise the frame waits for the
   callback, as ADR-0269 §2 sets out.
3. **The other hosts keep their rule**: each already starts an idle window's frame on request.

### Consequences

- Good, because a touch on an idle iOS or Android screen is shown up to one refresh sooner.
- Good, because the frame time stays the reading, and the runtime holds a delivered vsync between
  the last frame and the wake (ADR-0347), so the tick after it cannot move time backwards.
- Good, because iOS no longer runs a second frame inline behind a tick's frame for a handled
  input.
- Bad, because an idle iOS link and an idle choreographer take one more tick after the last frame
  before they stop.
- Bad, because a frame run at once that misses the refresh it aimed at, or one run for a new size in
  a refresh a tick already served, shares the next one with the frame of the tick after it.
- Bad, because the frame of a new size holds the main thread on iOS until Metal has scheduled it.
- Neutral, because key and text input, and a frame asked for by anything but the pointer input
  decision 1 lists or a new size (an animation), still wait for the tick on iOS; on Android any input
  event the looper hands the window counts.

### Confirmation

- The iOS and Android wiring is type-checked by CI's cross-typecheck job on `main`.
- Device runs of `perf.stop`'s `input_to_present` for a tap on an idle screen, before and after,
  on iOS and Android, are the row `input-frame-in-the-refresh-it-arrived-in` of
  `crates/flui-native/platform-parity.toml`.
- The first rotation after a launch, on a phone whose safe area changes with it, and a live resize on
  an iPad, with the frame of the new size run as it is laid out, are owed in the same row.
- No Linux test reaches either host's vsync source; the rule lives in the two hosts' frame paths.

## Pros and cons of the options

### 1. Keep waiting for the next tick

- Good, because no host changes.
- Bad, because a touch on an idle screen waits up to one refresh before its frame starts.

### 2. Copy the last frame's start and the period

- Good, because the source stops on the tick that delivered the last frame.
- Bad, because every path that delivers a frame has to update the copy, and iOS's handled-input
  frame did not.
- Bad, because the period is stale on a variable-rate display and after a move between screens.

### 3. Stop the source only on an idle tick

- Good, because the source's own state decides, on every display.
- Good, because a handled input's frame goes through the same demand.
- Bad, because the source takes one more tick before it stops.

### 4. As option 3, stamped on the refresh grid

- Good, because the frame's time lines up with the display's.
- Bad, because the stamp is an estimate from the last tick and the period, which ADR-0347
  decision 1 rules out and ADR-0269 rejected; on a variable-rate display the grid does not exist.

## More information

- Flutter 3.50.0 release notes, iOS: "Cleanup VSync infrastructure and improve iOS touch to
  present latency" (flutter/flutter#191444). flutter/flutter#197370 reports frame times older
  than the last one on touch-driven frames since that change.
- Revisit when a device run shows a frame started at once missing the refresh it aimed at more
  often than one started on the tick.

# ADR-0426: A frame an input asks for while the host's vsync source is idle runs at once

- **Status:** Proposed (2026-12-09)
- **Date:** 2026-12-09
- **Supersedes:** [ADR-0269](ADR-0269-the-choreographer-paces-android-frames.md) §2 only for the
  frame an input asks for while no choreographer callback is posted
- **Related:** [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  (what a frame request carries, and the clamp of a delivered vsync),
  [ADR-0268](ADR-0268-the-ios-display-link-paces-the-backgrounded-pump.md) (the iOS display link),
  [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)
  (production paced by the platform)
- **Sources:** `flutter/flutter@3.50.2`, cited inline

## Context and problem statement

Two hosts pause their vsync source while no frame is asked for and, on a request, wait for its
next tick: iOS resumes its `CADisplayLink` (`crates/flui-native/src/window/apple/ios.rs`,
`run_link_if_wanted`, `on_display_link`), and Android posts a choreographer callback and blocks
until it runs (ADR-0269 §2, `crates/flui-native/src/owner/android/looper.rs`). A touch on an idle
screen therefore waits up to one refresh before its frame starts, and that frame is shown one
refresh later still. ADR-0269 named this cost ("the first frame after idle waits up to one
refresh for the callback").

The other hosts start the frame on request:

| Host | Frame on request | Where |
|------|------------------|-------|
| Win32 | Runs now, stamped from DWM's composition timing | `window/windows/proc.rs`, `request_frame` |
| macOS | `setNeedsDisplay:` draws in the same run-loop turn | `window/apple/macos.rs`, `request_redraw` |
| Wayland | Delivered at once while no frame callback is out | `window/linux/wayland/frame.rs` |
| Web | `requestAnimationFrame`, which the browser runs after the input in the same frame | `owner/web.rs`, `start_raf_loop` |

Flutter 3.50 made the same change on iOS: a vsync request that arrives while the display link
is paused and while a UIKit event is being dispatched runs the frame at once
(`flutter/flutter@3.50.2 engine/src/flutter/shell/platform/darwin/ios/framework/Source/vsync_waiter_ios.mm:63-86`,
the flag set around the pointer packet in `FlutterEngine.mm:432-445`). Its frame start is the
reading and its target the reading plus one period, so the next display-link tick can report a
time older than the frame before it (flutter/flutter#197370, "Reported frame time is older than
the last one; clamping"). Android has no counterpart in Flutter.

When should a frame an input asks for start on iOS and Android?

## Decision drivers

- A touch on an idle screen is shown by the next refresh the frame can make, not one later.
- A frame request carries what the platform reports, never an invention (ADR-0347 decision 1).
- Two frames never aim at one refresh: a second frame queued behind the first is shown a refresh
  late and holds a buffer.
- An animation's frames stay paced by the platform's vsync (ADR-0353).
- The rule is one function the hosts share, tested on Linux; the hosts only read their clock and
  call it.

## Considered options

1. **Keep waiting for the next tick.**
2. **Run the frame at once when an input asks for it and the vsync source is idle, unless a frame
   ran less than one refresh period ago (the rule), stamped with the reading.**
3. **As option 2, stamped on the refresh grid** (the last tick plus whole periods).
4. **Flutter's rule:** run at once whenever the source is paused during an event, the frame's
   target the reading plus one period.

## Decision

Chosen option: 2, because it is the only one that starts the frame within the refresh the input
arrived in, reports no time the platform did not, and never queues a second frame behind one
that has not reached the screen.

1. **One rule.** `owner::input_frame::InputFrame::decide(last_frame, period, now)` answers
   `Now` or `NextVsync`, all three on the host's own monotonic clock as `Duration`s:
   - `NextVsync` when the period is unknown (no tick seen yet), or when the last frame the
     window delivered started less than one period before `now`;
   - `Now` otherwise, and when the window delivered no frame yet.
   A frame it runs `Now` is requested with `frame_request_now()`: the reading, no target. The
   runtime holds a delivered vsync between the last frame and the wake (ADR-0347), so the tick
   after it cannot move time backwards.
2. **iOS.** A touch or press the view hands to the runtime (`dispatch_input`) is followed, in
   the same UIKit callback, by the frame it asked for when the display link is paused, the
   lifecycle does not hold it, and the rule answers `Now`. The view records the start of each
   frame it delivers and the link's period at each tick. Otherwise the link resumes as before.
3. **Android.** A loop turn that processed input, found no choreographer callback posted and a
   redraw requested, delivers the frame in that turn when the rule answers `Now`. The loop
   records the start of each frame it delivers and the period the refresh-rate callback reports.
   Otherwise it posts the callback as ADR-0269 §2 sets out.
4. **The other hosts keep their rule.** Win32, macOS and Wayland already start an idle window's
   frame on request, and the browser runs `requestAnimationFrame` after the input of its frame.

### Consequences

- Good, because a touch on an idle iOS or Android screen is shown up to one refresh sooner.
- Good, because the frame time stays the reading, so no clamp is needed beyond ADR-0347's.
- Bad, because the frame runs inside the input callback on iOS, so UIKit's handling of the next
  event waits for it, as it would for the tick's frame.
- Neutral, because a frame asked for by anything but input (an animation, a resize) still waits
  for the tick.

### Confirmation

- `an_input_frame_runs_now_unless_a_frame_ran_within_a_period` (flui-native,
  `owner::input_frame`) pins the rule on Linux.
- The iOS and Android wiring is type-checked by CI's cross-typecheck job on `main`.
- Device runs of `perf.stop`'s `input_to_present` on iOS and Android, before and after, are rows
  of `crates/flui-native/platform-parity.toml`.

## Pros and cons of the options

### 1. Keep waiting for the next tick

- Good, because no host changes.
- Bad, because a touch on an idle screen waits up to one refresh before its frame starts.

### 2. Run at once unless a frame ran within a period, stamped with the reading

- Good, because the frame starts in the refresh the input arrived in.
- Good, because no second frame aims at a refresh another frame already aims at.
- Bad, because a touch within one period of the last frame still waits for the tick.

### 3. As option 2, stamped on the refresh grid

- Good, because the frame's time lines up with the display's.
- Bad, because the stamp is an estimate from the last tick and the period, which ADR-0347
  decision 1 rules out and ADR-0269 rejected; on a variable-rate display the grid does not exist.

### 4. Flutter's rule

- Good, because it is proven on iOS.
- Bad, because a touch soon after the last frame starts a second frame aimed at the same refresh.
- Bad, because its target, the reading plus one period, is an estimate, and the next tick can
  report an older time (flutter/flutter#197370).

## More information

- Flutter 3.50.0 release notes, iOS: "Cleanup VSync infrastructure and improve iOS touch to
  present latency" (flutter/flutter#191444).
- Revisit when a device run shows a frame started at once missing the refresh it aimed at more
  often than one started on the tick.

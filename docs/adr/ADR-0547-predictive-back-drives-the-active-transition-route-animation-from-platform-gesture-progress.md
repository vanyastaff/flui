# ADR-0547: Predictive Back drives the active transition route animation from platform gesture progress

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-27
- **Revised:** 2026-12-29: the Android host is built (§3), and what waits for the owner is the finger's last place; from Android 15 the finger's place comes through the view tree
- **Related:** [ADR-0255](ADR-0255-mobile-and-web-hosts.md) decision 3 (Android API 33+ `OnBackInvokedCallback` registration), [ADR-0254](ADR-0254-window-contract.md) §4 (`WindowHandler` requires every method with no default body), [ADR-0443](ADR-0443-a-nested-router-is-a-run-of-one-typed-stack-a-guard-decides-an-edit-before-it-commits-and-a-pops-result-is-typed-by-its-route.md) §3 (Back descent from one root)

## Context and problem statement

Android 13 (API 33) introduced `OnBackInvokedCallback`, which FLUI already registers only while `handles_back == true` so root-route Back runs the system back-to-home animation (ADR-0255). Android 14 (API 34) added `OnBackAnimationCallback` (`onBackStarted`, `onBackProgressed`, `onBackInvoked`, `onBackCancelled`) carrying live `android.window.BackEvent` progress (`0.0..=1.0`) and swipe edge (`EDGE_LEFT` / `EDGE_RIGHT`) for in-app predictive back transitions.

Without a gesture-progress seam, in-app pages on Android 14+ jump directly to a pop only on release instead of tracking the user's finger frame by frame.

Scope: `flui-platform` (`BackGestureEdge`, `BackGestureEvent`, `WindowHandler::back_gesture`), `flui-view` (`__runtime::{PredictiveBackEvent, BackParticipant::predictive_back, UrlOwnerSlot::predictive_back_for}`), `flui-runtime` (`UiRuntime::handle_back_gesture`, `PresentationState::predictive_back_active`), `flui-app` (`RuntimeEvent::BackGesture`), `flui-native` (`PredictiveBackState` in `window::back_invoked`, `WindowDelivery::dispatch_back_gesture`, `window::android::back_invoked`), `flui-testing` (`HeadlessHost::simulate_back_gesture`), and `flui-widgets` (`Route::predictive_back_controller`, `BackStacks` predictive back driver).

How should live platform back-gesture progress drive FLUI's route transitions while preserving `PopScope` vetoes, `LocalHistoryEntry`, `NavigationBlocker`, nested `Outlet` Back descent, and balanced `user_gesture_in_progress` lifecycle?

## Decision drivers

- Reuse the existing `TransitionRoute` `AnimationController` and `NavigatorHandle::did_start_user_gesture` / `did_stop_user_gesture` contract so both default transitions and custom `Router::transitions` animate automatically.
- Respect `PopScope(can_pop: false)`, `LocalHistoryEntry`, and `NavigationBlocker` before and during scrubbing: a vetoed route must never drag off-screen during `Progressed`, mid-gesture vetoes or blocks settle cleanly back to `1.0`, and `Committed` still invokes `PopScope::on_pop_invoked(Refused)` or `NavigationBlocker::on_blocked`.
- Follow ADR-0443 §3's Back descent: an active nested `Outlet` or local `Router` takes the predictive gesture ahead of its outer shell, and an inner stack that handles Back (including a vetoing `PopScope`) never falls through to scrub the outer page.
- Guard untrusted/out-of-order platform callbacks at the runtime seam (`PresentationState::predictive_back_active`) and in the pure-Rust `#![forbid(unsafe_code)]` state machine (`PredictiveBackState`) that clamps progress to `0.0..=1.0`, pins the `Started` edge, rejects non-finite inputs, and guarantees balanced `Started -> Progressed* -> Committed | Cancelled`.

## Considered options

1. Handle only discrete `back_requested` on release (Android 13 level).
2. Add `BackGestureEvent` to `WindowHandler`, enforce balanced gesture state at the seam and in `PredictiveBackState`, and drive the innermost poppable `TransitionRoute`'s `AnimationController` along `1.0 - progress` during the gesture.
3. Build a separate predictive-back overlay animation widget independent of `TransitionRoute`.

## Decision

Chosen option: 2, because it drives every existing `PageRoute`, `ParallaxPageTransition`, and custom `Router::transitions` builder with zero duplicate transition machinery and keeps `PopScope`, `NavigationBlocker`, and nested Back descent under one owner.

### §1. Platform and runtime contract

- `flui-platform` defines `BackGestureEdge::{Left, Right}` and `BackGestureEvent::{Started, Progressed, Committed, Cancelled}` and adds `WindowHandler::back_gesture(&self, event: BackGestureEvent)` (required method, no default body, ADR-0254 §4), delivered in the window's causal FIFO via `WindowDelivery::dispatch_back_gesture`.
- `flui-native`'s `PredictiveBackState` (`crates/flui-native/src/window/back_invoked.rs`, fed by one `hear(call, scale)`) and `UiRuntime::handle_back_gesture` (`crates/flui-runtime/src/ui_runtime/navigation.rs`) enforce balanced gesture transitions at the seam (for native and headless hosts alike), discard non-finite progress values, clamp progress to `0.0..=1.0`, and synthesize `Cancelled` if the window detaches or closes mid-gesture.
- On `Committed`, `UiRuntime::handle_back_gesture` finishes the active predictive gesture or falls back to `handle_system_back` when no predictive gesture was active (so `PopScope(can_pop: false)` still hears `Refused`).

### §2. Route animation driver

- `Route::predictive_back_controller` (implemented by `TransitionRoute`, forwarded by `ModalRoute`, `PageRoute`, `PopupRoute`) exposes the active route's `AnimationController`.
- On `Started`, the presentation's Back root descends (ADR-0443 §3) to the innermost visible navigator that handles Back; if that stack's top route has `RoutePopDisposition::Pop`, takes a single entry (`swipe_takes_one_entry`), and is not blocked by an active `NavigationBlocker` predicate (`would_block_pop`), it acquires its controller, binds the gesture to that Back root's registration ID, and calls `did_start_user_gesture()`. If an inner stack handles Back via a veto or local history, descent stops without falling through to an outer route.
- On `Progressed(p)`, the controller scrubs synchronously to `(1.0 - p).clamp(0.0, 1.0)` while `is_mounted() && is_route_current(route) && stands_for_single_top_entry(route)` (clearing `OverlayEntry::opaque` even on a direct jump to `ReverseSettled`); if superseded mid-gesture, the stale route animates back to `1.0`.
- On `Cancelled` and `Committed`, `did_stop_user_gesture()` remains held while the release animation (`controller.forward()` or `pop_paced`) is still running and fires once the controller settles (or on `unplace`), preventing curved transitions such as `ParallaxPageTransition` from snapping mid-flight. If the original Back root unmounted mid-gesture, `Committed` does not fall back to popping a newly mounted Back root.

### §3. Android API 34+ host bridge

- The callback `AndroidWindow` registers is an `OnBackAnimationCallback` from API 34 and an `OnBackInvokedCallback` on 33, one `java.lang.reflect.Proxy` over `FluiCallback` either way. `FluiCallback` hands the native library the method's name and its arguments as they are, so a further interface needs no change of the dex.
- **The Java main thread leaves what it hears in a line (`BackCalls`), and the owner takes it at its turn.** An owner that is behind gets the finger's last place in place of each one on the way, and of a gesture that ended before it heard of the start its outcome alone. Android 14 may start a second gesture before it says that the first was cancelled, and that end ends both. So the line holds one gesture and at most 64 Backs, and a page never replays an old swipe.
- **A Back from a button or a key** has no edge to draw from and stays a `back_requested`. A later Android says `EDGE_NONE` for one; 14 and 15 say the left edge at the point (0, 0), where no finger goes in.
- **From Android 15 the progress comes from the touches of the view tree.** The system tells the application the start and the end alone, and the decor view reads the finger between them from the moves it hands to the child that took the press. A native Activity hears its touches from the input queue before any view does, and a touch it answers as handled goes no further. So the looper answers a finger's touch as not handled, once it has read it, and `FluiView` takes it. A pen's touch keeps its answer: a pen that reaches the view tree reaches the system's handwriting too.
- Unregistering the callback, a lost native window and the window's end each cancel the gesture the handler follows. What Android says of it afterwards, to a callback registered again, is dropped until the next gesture starts. A Back that happened before the native window was lost is served.

### Consequences

- Good, because every `Router`, nested `Outlet`, and `PageRoute` transition scrubs smoothly with predictive back gestures without mid-flight curve jumps.
- Good, because `PopScope(can_pop: false)`, `LocalHistoryEntry`, and `NavigationBlocker` stay consistent across both discrete Back and predictive back gestures.
- Good, because the runtime, widget, and sanitizer pipeline is verified headlessly through `HeadlessHost::simulate_back_gesture` and `PredictiveBackState` unit tests.
- Bad, because non-transition routes without an `AnimationController` cannot scrub intermediate frames and fall back to discrete pop on commit.

### Confirmation

- What the calls of Android mean, in `crates/flui-native/src/window/back_invoked.rs`: `the_handler_hears_balanced_gestures_in_logical_pixels`, `a_back_that_is_no_swipe_is_a_request`, `an_owner_that_is_behind_hears_the_last_place_of_the_finger`, `a_gesture_that_ended_unheard_leaves_its_outcome`, `a_gesture_cut_off_by_unregistering_is_over` and `only_so_many_backs_wait`. Which devices a swipe ran on is in [gaps](../gaps.md).
- End-to-end headless tests in `crates/flui-widgets/tests/url_owner.rs`: `predictive_back_scrubs_transition_cancels_cleanly_commits_pop_and_respects_pop_scope` and `predictive_back_handles_mid_gesture_push_nested_inner_veto_and_unbalanced_events`.

## Pros and cons of the options

### 1. Discrete `back_requested` only

- Good, because no new platform event exists.
- Bad, because Android 14+ predictive back feels abruptly snapped rather than finger-driven.

### 2. Drive `TransitionRoute`'s `AnimationController` via `BackGestureEvent`

- Good, because custom and default transitions work out of the box and `user_gesture_in_progress` stays consistent with iOS edge-swipe gestures.
- Bad, because routes with no `AnimationController` (non-transition routes) fall back to discrete pop on commit.

### 3. Separate predictive-back wrapper widget

- Bad, because it diverges from `TransitionRoute` and double-animates pages that already have transitions.

## More information

- `OnBackAnimationCallback` and `BackEvent` (API 34), and `EDGE_NONE`: <https://developer.android.com/reference/android/window/OnBackAnimationCallback>, <https://developer.android.com/reference/android/window/BackEvent>.


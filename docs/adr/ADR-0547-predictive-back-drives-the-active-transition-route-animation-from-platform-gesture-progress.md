# ADR-0547: Predictive Back drives the active transition route animation from platform gesture progress

- **Status:** Accepted (2026-12-27)
- **Date:** 2026-12-27
- **Related:** [ADR-0255](ADR-0255-mobile-and-web-hosts.md) decision 3 (Android API 33+ `OnBackInvokedCallback` registration), [ADR-0254](ADR-0254-window-contract.md) §4 (`WindowHandler` requires every method with no default body), [ADR-0443](ADR-0443-a-nested-router-is-a-run-of-one-typed-stack-a-guard-decides-an-edit-before-it-commits-and-a-pops-result-is-typed-by-its-route.md) §3 (Back descent from one root)

## Context and problem statement

Android 13 (API 33) introduced `OnBackInvokedCallback`, which FLUI already registers only while `handles_back == true` so root-route Back runs the system back-to-home animation (ADR-0255). Android 14 (API 34) added `OnBackAnimationCallback` (`onBackStarted`, `onBackProgressed`, `onBackInvoked`, `onBackCancelled`) carrying live `android.window.BackEvent` progress (`0.0..=1.0`) and swipe edge (`EDGE_LEFT` / `EDGE_RIGHT`) for in-app predictive back transitions.

Without a gesture-progress seam, in-app pages on Android 14+ jump directly to a pop only on release instead of tracking the user's finger frame by frame.

Scope: `flui-platform` (`BackGestureEdge`, `BackGestureEvent`, `WindowHandler::back_gesture`), `flui-view` (`PredictiveBackEvent`, `BackParticipant::predictive_back`, `UrlOwnerSlot::predictive_back`), `flui-runtime` (`UiRuntime::handle_back_gesture`, `PresentationState::predictive_back_active`), `flui-app` (`RuntimeEvent::BackGesture`), `flui-native` (`PredictiveBackState` in `window::back_invoked`, `WindowDelivery::dispatch_back_gesture`, and future Android API 34+ `OnBackAnimationCallback` JNI bridge), `flui-testing` (`HeadlessHost::simulate_back_gesture`), and `flui-widgets` (`Route::predictive_back_controller`, `BackStacks` predictive back driver).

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
- `flui-native`'s `PredictiveBackState` (`crates/flui-native/src/window/back_invoked.rs`) and `UiRuntime::handle_back_gesture` (`crates/flui-runtime/src/ui_runtime/navigation.rs`) enforce balanced gesture transitions at the seam (for native and headless hosts alike), discard non-finite progress values, clamp progress to `0.0..=1.0`, and synthesize `Cancelled` if the window detaches or closes mid-gesture.
- On `Committed`, `UiRuntime::handle_back_gesture` finishes the active predictive gesture or falls back to `handle_system_back` when no predictive gesture was active (so `PopScope(can_pop: false)` still hears `Refused`).

### §2. Route animation driver

- `Route::predictive_back_controller` (implemented by `TransitionRoute`, forwarded by `ModalRoute`, `PageRoute`, `PopupRoute`) exposes the active route's `AnimationController`.
- On `Started`, the presentation's Back root descends (ADR-0443 §3) to the innermost visible navigator that handles Back; if that stack's top route has `RoutePopDisposition::Pop` and `can_pop()`, it acquires its controller and calls `did_start_user_gesture()`. If an inner stack handles Back via a veto or local history, descent stops without falling through to an outer route.
- On `Progressed(p)`, the controller scrubs synchronously to `(1.0 - p).clamp(0.0, 1.0)` while `is_mounted() && is_route_current(route)`; if superseded mid-gesture, the stale route animates back to `1.0`.
- On `Cancelled`, the controller animates forward back to `1.0`, keeping the route mounted, and calls `did_stop_user_gesture()` under `FirstPanic`.
- On `Committed`, if superseded mid-gesture the stale route restores to `1.0` without popping the newer route; if a `PopScope`, `LocalHistoryEntry`, or `NavigationBlocker` became active mid-gesture it is honoured and the route restores to `1.0`; otherwise the route pops via `pop_paced` from its current animated value, always pairing `did_stop_user_gesture()` under `FirstPanic`.

### §3. Android API 34+ host bridge

- Android's `OnBackAnimationCallback` JNI registration in `FluiCallback` (`classes.dex` and `crates/flui-native/src/window/android/back_invoked.rs`) feeds `PredictiveBackState` and `WindowDelivery::dispatch_back_gesture` on API 34+. Until that `classes.dex` bridge lands, Android continues to deliver discrete API 33 `OnBackInvokedCallback` events and §3 is tracked in `docs/gaps.md`.

### Consequences

- Good, because every `Router`, nested `Outlet`, and `PageRoute` transition scrubs smoothly with predictive back gestures.
- Good, because `PopScope(can_pop: false)`, `LocalHistoryEntry`, and `NavigationBlocker` stay consistent across both discrete Back and predictive back gestures.
- Good, because the runtime, widget, and sanitizer pipeline is headlessly verified through `HeadlessHost::simulate_back_gesture` and `PredictiveBackState` unit tests.
- Neutral, because §3 (Android API 34+ `OnBackAnimationCallback` in `classes.dex`) and live device verification remain tracked in `docs/gaps.md` and `crates/flui-native/platform-parity.toml`.

### Confirmation

- Pure-Rust sanitizer tests in `crates/flui-native/src/window/back_invoked.rs`: `predictive_back_state_sanitizes_progress_ordering_and_retirement`.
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

- Android `OnBackAnimationCallback` & `BackEvent` (API 34): <https://developer.android.com/reference/android/window/OnBackAnimationCallback>.


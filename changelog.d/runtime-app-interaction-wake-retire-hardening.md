### Fixed

- **`flui-runtime`**: prevent `OwnerHost` from deadlocking in `DeliveryClaim::Executing` when a deferred text-input lock grant panics after stalled text sizing, by restoring the claim via an RAII guard, containing post-turn runtime queries, and running reopened commit anchors under `UiRuntime::enter`.
- **`flui-runtime`, `flui-interaction`**: stop and retire `DragOwner` inside `UiRuntime::drop` before resuming earlier failures so pending OS drops conclude with `DropConclusion::Failed` and held drag items and observers drop individually under containment.
- **`flui-interaction`, `flui-runtime`**: route `PointerCapture` release, hover-unfreeze, and gesture arena deadline/observer wakes through the presentation frame requester and report released captures and pending hover refreshes in `GestureBinding` and `UiRuntime::has_pending_input_work`.
- **`flui-app`**: omit logical runtime deadlines in `AppRuntime::next_wake` when `OwnerHost` is checked out (`DispatchError::Busy`) and guard `APP_RUNTIME` borrows in wake and turn deadline hooks against nested modal loop re-entry.
- **`flui-runtime`**: continue delivering staged `SystemUiOverlayStyle` updates and post-`mark_rendered` animation and pointer-sample wakes in `UiRuntime::render_frame` before resuming a hover-refresh panic.

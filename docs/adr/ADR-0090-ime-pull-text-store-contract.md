# ADR-0090: IME talks to a pull text-store contract with edits and asynchronous locks

- **Status:** Accepted (2026-09-26)
- **Date:** 2026-09-25
- **Revised:** 2026-10-11 — current Win32 host/observer wiring is distinguished from pending acceptance and the controller-lock interim.
- **Revised:** 2026-10-30 — the macOS row: edits take an `Async` read-write lock, queries keep `Sync`.
- **Related:** [ADR-0135](ADR-0135-win32-text-services-hold-the-text-store-on-the-owner-thread.md)
  (the Win32 TSF host of this contract)
- **Amended by:** [ADR-0348](ADR-0348-android-text-input-loses-no-edit-and-restarts-the-keyboard-only-for-its-composition.md) (2026-11-16, after ADR-0247): the Android row of the
  platform mapping, and the GameActivity hypothesis in Consequences, rejected.
- **Superseded-by:** [ADR-0142](ADR-0142-text-store-commit-gate-and-owner-code-containment.md),
  in part: §1's one change notification per session (the owner hears only of committed-text
  changes, after the lock is released), §2's reporting of a failure after a projected grant, §3's
  reading of `TextInputOwner::active_store`, and the interim implementation's write-back. The
  rest of this ADR stands.
  [ADR-0348](ADR-0348-android-text-input-loses-no-edit-and-restarts-the-keyboard-only-for-its-composition.md) for the
  Android row of the platform mapping, which it states whole.
- **Supersedes in part:** [ADR-0030](ADR-0030-platform-text-input-ime-capability.md) §1
  (the winit-shaped push vocabulary as the contract) and the push-only shape of §2
- **Related:** [ADR-0037](ADR-0037-presentation-ownership-domains.md) §5 (who owns a text-input
  session), [ADR-0069](ADR-0069-a-keydown-produces-one-semantic-event.md) (one text-editing
  authority; the input method is a route), [ADR-0078](ADR-0078-rules-live-in-types-and-lints.md)
  (capability acquisition), [ADR-0082](ADR-0082-platform-api-contract-crate.md) (the trait moves
  to `flui-platform`), [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) (the layout that
  answers geometry queries)
- **Refs:** decision D10 and owner decision 8 in the [decision index](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/design/decisions.md);
  panel record in
  [`report-decisions.ru.md`](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-09-25-architecture-review/report-decisions.ru.md) §8;
  roadmap exit B1 (Windows with Narrator and a Japanese IME)

> **Sections not yet accepted:** §3 and §5.

## Context

[ADR-0030](ADR-0030-platform-text-input-ime-capability.md) made the IME contract winit's push
model: the platform pushes `ImeEvent::{Enabled, Preedit, Commit, Disabled}`
(`crates/flui-platform/src/text/ime.rs`) and the framework pushes back two things,
`set_ime_allowed` and `set_ime_cursor_area` (`crates/flui-platform/src/text/input.rs`,
the whole `PlatformTextInput` trait). The platform never asks the framework anything. Its §1
already noted that Android's `InputConnection` is a pull model and left the bridge to "the backend
that needs it".

Three of the platforms FLUI targets are pull models, and the push shape cannot serve them:

- **Windows.** Text Services Framework talks to an `ITextStoreACP`: the text service asks for the
  text in a range, the selection, the screen rect of a range and the character at a point, and it
  *edits* the document (`SetText`, `InsertTextAtSelection`) under a document lock it requests with
  `RequestLock`. The application may grant that lock later (`TS_S_ASYNC`). Reconversion, dictation
  (Win+H) and the candidate window all go through these queries. FLUI's Win32 backend has no IME
  code at all: no `WM_IME*`, `ITextStore*`, `ITfThreadMgr` or `ImmGetContext` anywhere under
  `crates/`, no `text_input()` override (the implementations are headless, macOS and winit only:
  `crates/flui-native/src/window/headless.rs:1078`,
  `crates/flui-native/src/window/apple/macos.rs:1337`,
  and the winit window, since deleted with that host), and no text-services feature of the
  `windows` crate enabled (`crates/flui-native/Cargo.toml:89-105`).
- **macOS.** `NSTextInputClient` is a pull protocol too, and the backend already implements the
  query half with nothing to answer from: `attributedSubstringForProposedRange:actualRange:` returns
  `nil` (`crates/flui-native/src/text/apple/macos.rs:447`) and
  `characterIndexForPoint:` returns `NSNotFound` because "this view owns no text"
  (`macos.rs:517-526`). `selectedRange` answers `{NSNotFound, 0}` outside a composition
  (`macos.rs:414`). Reconversion and the Services menu cannot work while the view has no
  document to read.
- **Android.** `InputConnection` asks for text before and after the cursor, deletes surrounding
  text and sets composing regions.

The framework side has the document but no store surface: `TextEditingController` holds an
`Arc<Mutex<ControllerInner>>` (`crates/flui-widgets/src/text/controller.rs:263`) whose offsets are
UTF-8 bytes (`controller.rs:34`), while macOS already converts UTF-16 `NSRange`s at the boundary
(`crates/flui-native/src/text/apple/macos.rs:142-145`). The session owner is
`flui_interaction::text_input::TextInputOwner`, which imports the platform trait directly
(`crates/flui-interaction/src/text_input/mod.rs:27`) and routes events through
`ImeEventCallback = Rc<dyn Fn(&ImeEvent)>` (`flui_interaction::text_input::ImeEventCallback` at `c2ba3ae51`).

The panel first proposed a read-only store. Verification found that TSF needs edits and a lock
that can be granted later, and that a kit testing only reads would certify a contract Windows
cannot use; the contract below includes both.

## Decision

### 1. The contract is a text store the platform pulls from

A text field that accepts IME implements a synchronous text-store surface, called on the owner
thread, in `flui-platform` ([ADR-0082](ADR-0082-platform-api-contract-crate.md)):

- **Reads:** document length; text in a range; the selection (anchor and active end); the
  composing range, if any; the screen rect of a range (window-root logical pixels, the coordinate
  space [ADR-0030](ADR-0030-platform-text-input-ime-capability.md) §7 fixed); the index at a point.
- **Edits:** replace a range with text; insert at the selection; set the selection; set or clear
  the composing range. Each edit reports the resulting change (range replaced, new length,
  new selection) so the backend can emit its platform's change notification
  (`ITextStoreACPSink::OnTextChange`, `OnSelectionChange`).
- **Offsets are UTF-16 code units** on this surface, because TSF (ACP), AppKit (`NSRange`) and
  Android all count them. The field's own representation stays whatever it is; the conversion
  lives once, in a shared helper next to the contract, not in each backend.
- **Locks.** Reads and edits happen only inside a lock the platform requested: read-only or
  read-write, synchronous or asynchronous. A request made while the field cannot grant it (it is
  inside its own edit, or inside a frame transaction) is answered "granted later"
  (`TS_S_ASYNC`'s meaning) and the grant runs at the next owner-thread anchor where commands may
  commit ([ADR-0027](ADR-0027-owner-affine-ui-realms.md) §3). A synchronous request that cannot be
  granted is refused with a typed error, never blocked on. Edits made under a platform lock are
  one undo step and one change notification to the widget.
- The implementor is the field's editing state over its text layout (a `TextFieldState` over
  Parley, [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)); the controller's
  `Arc<Mutex<…>>` does not survive into this surface. Until then the built-in field implements
  it over today's state ("Interim implementation" below).

The surface is `flui_platform::text::store`:

- `TextStore` (owner thread, shared as `Rc<dyn TextStore>`, not `Send`): `status`,
  `request_lock`, `run_deferred_grants`, `set_commit_gate`, `set_observer`. `TextStoreObserver`
  is the platform's sink: `text_changed(TextChange)`, `selection_changed`, `layout_changed`,
  `status_changed`, never called while a lock is held or the store's commit gate is shut (what
  waited is sent by the next `run_deferred_grants` at the latest), so a sink may answer a
  notification with a synchronous lock.
- A lock is a closure: `LockGrant::Read(FnOnce(&dyn TextStoreRead))` or
  `LockGrant::ReadWrite(FnOnce(&mut dyn TextStoreEdit))`, requested with `LockTiming::{Sync,
  Async}`, answered `LockOutcome::{Granted, Deferred}` or `TextStoreError::SyncLockUnavailable`
  (`TS_E_SYNCHRONOUS`) / `DeferredQueueFull`. Editing under a read lock does not compile (`flui-platform`'s
  `tests/compile_fail/a_read_lock_admits_no_edit.rs`). `LockArbiter` is the one lock state machine every store embeds.
- Reads (`TextStoreRead`): `document_len`, `text`, `selection` (`Selection { anchor, active }`),
  `composition` (`Composition { range, hides_caret }`), `rect_for_range` (`RangeRect`),
  `document_bounds`, `index_at_point` (`PointMode { round_to_nearest_edge,
  nearest_when_outside }`, TSF's two independent `GXFPF_*` flags). Edits (`TextStoreEdit`):
  `replace` and `insert_at_selection` (each returning a `TS_TEXTCHANGE`-shaped
  `TextChange`), `set_selection`, `set_composition`.
- Offsets are `Utf16Offset`/`Utf16Range`; `text_store::utf16` is the one converter, and an
  offset past the end or inside a surrogate pair is an `OffsetError`, never a clamp.
- "Commits closed" is the UI runtime's frame transaction, and a type a store cannot skip: each
  presentation's `TextInputOwner` holds a `CommitGate` and installs it into every store it
  attaches (`TextStore::set_commit_gate`), and the store's `LockArbiter` reads it on every
  request, so a store has no transaction flag of its own. `flui-app`'s `UiRuntime::drive_frame`
  shuts every presentation's gate for the whole `drive_frame_with_lane` call (begin frame
  through post-frame callbacks) and runs the commit anchor (`run_deferred_grants`) after it
  returns, with the scheduler `Idle`, per ADR-0027 §3. A store replaced or detached inside the
  transaction keeps its queued grants for that anchor.
- One read-write session is one change notification to the widget. There is no undo stack in
  the framework yet, so "one undo step" has nothing to apply to; it binds the first undo
  implementation. Under [ADR-0142](ADR-0142-text-store-commit-gate-and-owner-code-containment.md)
  items 1 and 2, the owner of the field — `on_changed`, a form field — hears of a session only
  when it changed the committed text, and only after the session's lock is released.

### 2. The push vocabulary becomes a projection

`ImeEvent` stays as the adapter for push-model sources (winit today).
`flui_platform::text::store::project_ime_event` translates `Preedit`/`Commit`/`Disabled` into
store edits under a read-write lock, and `TextInputOwner::dispatch` calls it for the active
client, so there is one editing path. The lock is **asynchronous**, not synchronous as first
written: a push event that arrives while the store cannot grant a lock (inside a frame
transaction, or inside another session) is then applied in order at the next commit anchor
instead of being dropped. A preedit's composition carries `hides_caret` for winit's
`cursor: None`. Kept from [ADR-0030](ADR-0030-platform-text-input-ime-capability.md):
§3 (one active client per presentation, token-guarded detach), §5 (composing state is one value),
§6 (rendering the composing region, including its single-line limit) and §7 (the candidate window
follows the composition, one rect). Kept from
[ADR-0069](ADR-0069-a-keydown-produces-one-semantic-event.md): a key press produces one semantic
event, and the input method is a route, not a second producer.

§4's rule that `Disabled` mid-composition strips the uncommitted text is winit behaviour. Under TSF the
equivalent is the text service ending its composition with a final edit (commit or removal)
through the store; the store never strips on its own. The winit strip therefore lives in the
projection, as an explicit edit.

### 3. Windows uses TSF and UIA text patterns from the first line

The Win32 backend implements `ITextStoreACP` over the store and exposes the same store to
assistive technology through UI Automation `TextPattern` and `ValuePattern`. IMM32 is not a
fallback path. Mock `ITextStoreACP` unit tests (the shape Chromium's TSF bridge tests use) land
with the backend.

### 4. A public, headless conformance kit

`flui-testing` ships a versioned conformance kit that any crate runs against its own text
widget. It behaves like a TSF-style client: it requests locks asynchronously, edits from the IME
side, and checks reads against edits. It covers surrogate pairs, grapheme clusters that span
several UTF-16 units, composing ranges, async grants that arrive after a frame, refused
synchronous locks, and rect/point queries against layout. The built-in text field passes the same
kit. This kit, not a live session, is the H0 gate for IME.

The kit is `flui_testing::text_store_kit`, versioned by `KIT_VERSION` (2 since ADR-0142's owner
notification rules; version 1's cases are unchanged): a field supplies a `TextStoreFixture` (its store, a
reset, an app-side edit, a commit anchor, its own change count, a hook run inside its owner
notification, and its capabilities) and calls `assert_conforms`. The kit holds frame transactions itself,
through a `CommitGate` it installs with `set_commit_gate`, so no fixture can stand in for a
store that ignores its gate. Each `Case` names the
version that added it, so a pinned version never grows. `flui_platform::text::store::
InMemoryTextStore` is the test-only minimal field, with `text_store_kit::InMemoryFixture` as the
worked example; the kit's own tests wrap it with one fault each and assert the kit catches every
one.

## Owner notification and owner-code containment

[ADR-0142](ADR-0142-text-store-commit-gate-and-owner-code-containment.md) decides what the
field's owner sees (the committed text), when it hears of a session (after the lock is released,
before the next grant), what happens to a session the application overtook, how a field resolves
a composition when it loses its input, and how every call into code the store does not control is
contained.

## Interim implementation

`EditableText` implements `TextStore` over `TextEditingController` and `RenderEditable`
(`crates/flui-widgets/src/text/text_store.rs`) until a `TextFieldState` over the Parley layout (§1) replaces both
behind the same trait. The controller's `Arc<Mutex<…>>` survives behind the trait for now: the
store reads a snapshot of it when a lock opens and writes a read-write session back once,
checking the controller's generation in the same critical section (ADR-0142 item 3); its
listeners and `on_changed` run in `settle` (ADR-0142 item 2). There is no undo stack. Converting offsets walks the text (O(n)), fine for single-line fields; multiline
needs a cached index. A push event queued behind a frame lands before a later key press (the key
handler runs queued grants first), but a programmatic `set_text` made while a grant is queued goes
ahead of it. App edits reach the observer at the next frame, key press or lock request, since
controller listeners are `Send + Sync` and the store is not.

A pull platform receives the focused store through an owner-thread `TextStoreHost`
([ADR-0135](ADR-0135-win32-text-services-hold-the-text-store-on-the-owner-thread.md));
`TextInputOwner::active_store` is removed (ADR-0142 item 7). Win32 windows activate
their owner-thread text services and offer that host under ADR-0135. The TSF adapter
consumes the store's observer and text-geometry queries; push-only backends still
use the projection. This wiring does not close every native IME/UIA acceptance
condition in §3/§5, and the controller-lock interim above remains.

## Divergences

- **Platform selection is exact.** A selection the platform sets is kept at any scalar
  boundary, including inside a grapheme cluster (TSF and AppKit address scalars); a tap or an
  arrow key still snaps to graphemes, as the controller always has. The platform half is pinned
  by the kit's `selection_inside_a_grapheme_is_kept_exactly` ([`flui-widgets/ARCHITECTURE.md`](../../crates/flui-widgets/ARCHITECTURE.md#platform-selection-is-exact-user-selection-snaps));
  the tap and arrow-key snapping is **Unasserted:** no test pins this.
- **Obscured means protected.** An obscured field reports `status().protected`: text reads
  return `Protected`, while edits, selection and geometry (through the mask) work. Pinned by
  `obscured_editable_text_conforms_to_kit_v1`.
- **Composition tracking.** An edit that does not touch the composition shifts it; one that
  overlaps it, or inserts strictly inside it, clears it; no edit creates or extends one. Pinned
  by the kit's `edit_shifts_an_untouched_composition_and_clears_an_overlapped_one`.

## Platform mapping

No backend code exists for any of these yet; this is the shape each backend implements.

| Platform | Mapping |
|---|---|
| Windows, TSF `ITextStoreACP` (ACP offsets are UTF-16) | `RequestLock(TS_LF_READ\|TS_LF_READWRITE [\|TS_LF_SYNC])` → `LockGrant::{Read, ReadWrite}` with `LockTiming::{Sync, Async}`; `Granted` sets `*phrSession` to `OnLockGranted`'s HRESULT (the grant calls it), `Deferred` returns `TS_S_ASYNC`, `SyncLockUnavailable` returns `TS_E_SYNCHRONOUS`. `GetStatus` → `status()` (protected → an `IS_PASSWORD` input scope); `GetEndACP` → `document_len`; `GetText` → `text`, one `TS_RT_PLAIN` run; `GetSelection` → `selection()` (`TS_AE_START` when active < anchor, `fInterimChar` false). `SetSelection` → `set_selection`; `SetText` → `replace`; `InsertTextAtSelection` → `insert_at_selection` (`TF_IAS_QUERYONLY` answered from `selection()`); `QueryInsert` returns the range as given. `GetTextExt` → `rect_for_range` in screen physical pixels (`pfClipped` from `clipped`, `NoLayout` → `TS_E_NOLAYOUT`); `GetScreenExt` → `document_bounds`; `GetACPFromPoint` → `index_at_point` (`GXFPF_NEAREST` → `Nearest`, else `Exact`; `PointOutside` → `TS_E_INVALIDPOINT`). `AdviseSink`/`UnadviseSink` → `set_observer` (`OnTextChange`, `OnSelectionChange`, `OnLayoutChange(TS_LC_CHANGE)`, `OnStatusChange`). `ITfContextOwnerCompositionSink` `OnStart`/`OnUpdate`/`OnEndComposition` → `set_composition` inside the text service's read-write session. Embedded-object verbs return `E_NOTIMPL`; no attributes are reported. Errors: `Offset` → `TS_E_INVALIDPOS`, `Detached` → `E_UNEXPECTED`, `DeferredQueueFull` → `E_FAIL`. A panic in the owner's notification after a grant (ADR-0142 item 2) does not change the answer: `S_OK`, with `*phrSession` from `OnLockGranted`. No field is read-only yet, so `TS_SD_READONLY` and `TS_E_READONLY` have no source; the status flag and the error are added with the first read-only field. UIA `TextPattern`/`ValuePattern` read the same store under sync read locks. |
| macOS, `NSTextInputClient` (`NSRange` is UTF-16) | Every call is synchronous. Queries use a `Sync` read lock; a refused lock returns the empty answers (`nil`, `{NSNotFound, 0}`), never blocks and never answers stale. Edits (`insertText:`, `setMarkedText:`, `unmarkText`) use an `Async` read-write lock, as Web does, so a key typed while a frame transaction holds the store runs after it instead of being dropped; host requests made inside a store call wait for it to return. `markedRange`/`hasMarkedText` → `composition`; `selectedRange` → `selection().range()`; `attributedSubstringForProposedRange:actualRange:` → `text` over the clamped range, returned as `actualRange`; `firstRectForCharacterRange:actualRange:` → `rect_for_range` through `convertRectToScreen` with a flipped y (single-line today); `characterIndexForPoint:` → `index_at_point(Nearest)` or `NSNotFound`. `setMarkedText:selectedRange:replacementRange:` → `replace` of the replacement range, else the composition, else the selection, then `set_composition(hides_caret: false)` and `set_selection`; `insertText:replacementRange:` → `replace` and clear the composition; `unmarkText` → clear the composition keeping the text (unlike winit's `Disabled`). `layout_changed` → `invalidateCharacterCoordinates`; an app edit overlapping the composition → `discardMarkedText`. The backend's own UTF-16 converter is replaced by `text_store::utf16`. |
| Linux, winit (X11 XIM, Wayland) | Push-only: through `project_ime_event`. The candidate area comes from `rect_for_range` over the composition or the caret. |
| Linux, native Wayland `text-input-v3` (if a backend bypasses winit) | `set_surrounding_text` takes UTF-8 byte cursor and anchor (at most 4000 bytes), read under a sync read lock; `delete_surrounding_text` → `replace`; `preedit_string` byte cursors are handled as the projection handles them; `done(serial)` is one read-write lock. |
| Linux, IBus over D-Bus; AT-SPI | IBus counts Unicode scalars, so a scalar↔UTF-16 helper is needed then. AT-SPI `Text` reads through the store. |
| Android | Superseded by [ADR-0348](ADR-0348-android-text-input-loses-no-edit-and-restarts-the-keyboard-only-for-its-composition.md) §3, which states the Android rule: asynchronous, through `FluiView`, whose `InputConnection` answers the input method from a mirror of the store on the Java main thread and never waits for the owner; each reported edit is the diff of the mirror against the publication it was made on, replayed under an `Async` read-write lock in order. Offsets are UTF-16 code units. |
| Web | A hidden-input bridge implements the same store. |

### 5. Live evidence stays in exit B1

The live check — a Japanese IME composing and converting (for example "toukyou" to 東京), with
Narrator reading the label and the field — belongs to roadmap exit B1 and is recorded as platform
evidence, not run as a merge gate: a human session cannot gate a merge. Until it is recorded, the
Windows row in [`docs/BETA.md`](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/BETA.md) says "no IME". An automated Windows IME device check
([`cargo xtask device windows-ime`](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/xtask/src/device.rs): romaji through virtual keys with the IME open, read back
through UIA `TextPattern`) runs on a maintainer host or VM, because the hosted runner's language
set is unverified.

## Alternatives considered

- **Keep ADR-0030's push model and bridge in each backend.** Rejected: the bridge would have to
  invent the document it is asked about. macOS already shows the result — `nil` substrings and
  `NSNotFound` indices (§Context).
- **A read-only store.** Rejected by verification: TSF edits the document and may take its lock
  asynchronously. A kit that exercised only reads would pass on a contract Windows cannot use.
- **IMM32 on Windows.** Rejected: it has no document model for reconversion or dictation, and
  Flutter's Windows embedder on IMM32 carries open issues it cannot close there (#182876,
  #191196, as cited by the panel).
- **winit's IME on Windows.** Rejected for the same reason; winit's vocabulary is the push model
  this ADR replaces.
- **Make the live Windows session an H0 gate.** Rejected: there is no Win32 IME code to gate
  yet, and AGENTS.md does not allow a human session on the merge path.

## Consequences

- `PlatformTextInput` grows from two setters into the store contract; it moves with
  [ADR-0082](ADR-0082-platform-api-contract-crate.md), which also removes the
  `flui-interaction → flui-native` import at `crates/flui-interaction/src/text_input/mod.rs:27`.
- `TextEditingController`'s locking buffer is replaced by an owner-thread editing state; widget
  code that reads the controller from another thread breaks, which is the intent.
- UTF-16 conversion becomes one tested helper. The macOS backend's own converter is replaced by
  it, and its `nil`/`NSNotFound` answers become real answers.
- Multiline editing still needs [ADR-0030](ADR-0030-platform-text-input-ime-capability.md) §6's
  single-line limit revisited; the store contract is line-agnostic, the rendering is not.
- Android IME may need GameActivity rather than the current `native-activity`
  (`crates/flui-native/Cargo.toml:162`); that is a hypothesis to test when the Android backend
  implements the store, not a decision here. **Amended (2026-10-17):** rejected by
  [ADR-0247](ADR-0247-android-java-view.md); `NativeActivity` stays, and a `flui-native` view
  loaded from the native library carries the `InputConnection`.
- Web has no IME today; a hidden-input bridge would implement this same store.

## Verification

In place:

- §1: `flui-platform` `text_store::utf16::tests` (surrogates, combining marks, ZWJ, flags,
  round trips, refusals), `text_store::lock::tests` (a sync request inside a session is refused,
  deferred grants run FIFO, a full queue refuses, and `a_panicking_grant_releases_the_lock`), and the
  `tests/compile_fail/a_read_lock_admits_no_edit.rs`.
- §2: `text_store::projection::tests` (preedit, cursor mapping and clamping, `cursor: None`,
  empty preedit with and without a composition, X11 start/end, commit, direct commit,
  `Disabled`, and a push event while commits are closed applying in order at the next anchor);
  `flui-widgets` `focus_gain_attaches_an_ime_client_and_routes_preedit_to_the_controller` (an
  IME event the UI runtime receives is projected onto the attached store) and
  `typing_after_a_deferred_commit_lands_after_the_commit` (an attached store follows the
  owner's frame transaction); `flui-runtime`
  `a_text_store_lock_requested_during_a_frame_is_granted_after_the_drive_returns` (the grant
  runs in `Idle`); `flui-app` `runner_frame_ordering`'s scan that every runner drives frames
  through `UiRuntime::drive_frame`; the existing `EditableText` IME tests, now through the projection.
- §4: `flui-testing` `tests/text_store_kit.rs` (`in_memory_store_conforms_to_kit_v1` and one
  `kit_fails_a_store_that_…` test per fault, including a store that ignores the commit gate it
  is handed and one that notifies inside a transaction); `flui-widgets` `tests/text_store_kit.rs`
  (`editable_text_conforms_to_kit_v1`, `obscured_editable_text_conforms_to_kit_v1`) and
  `tests/editable_text.rs`'s `text_store` module (offset mapping, one `on_changed` per session,
  exact platform selection, controller swap, `layout_changed`, `Detached` after dispose, a lock
  from a post-frame callback, typing after a deferred commit).

Outstanding:

- Mock `ITextStoreACP` unit tests in the Win32 backend (§3), clippy-only in CI like the rest of
  Win32 until a Windows test job runs them.
- A winit backend test that a `Preedit`/`Commit` sequence produces the same store edits as the
  kit's `tsf_style_conversion_script` (§2). The projection's own tests pin each event; nothing
  yet compares the two paths end to end.
- [`cargo xtask device windows-ime`](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/xtask/src/device.rs) on a host with ja-JP installed, and the recorded B1 evidence
  (§5).

# ADR-0445: A window's native journal records each key it delivered, at the delivery seam

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-14
- **Related:** [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md) §4 (the native
  recordings this adds a row to) and §5 (the redaction it follows),
  [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) §11 (the driver's native recordings, which carry the row)
- **Sources:** `flutter/flutter@7ba05ddf9b7af365a5d690bd7c42718d74a17a75` (tag 3.50.2)

## Context and problem statement

ADR-0215 §4 journals what a native host delivers before the application hears it: a registry's
pointer readings, and a window's stream of input method events, text store locks and close
requests. Keys are not journalled by any host, so a session recorded on a device replays without
its keys, and the order of a key and the composition around it (the case where key handling and
input methods disagree) is lost.

| Fact on `main` | Where |
|:--|:--|
| Every host hands a translated `KeyEvent` to its window through one call | `WindowDelivery::dispatch_input`, `crates/flui-native/src/owner/window_delivery.rs` |
| That call journals an input method event and nothing else | the `native-capture` block at its top |
| The translation reads the OS while it runs on five of six host families | Win32 drains the `WM_CHAR` burst with `PeekMessageW` and reads `GetKeyState`; AppKit hands the key to `interpretKeyEvents`, which owns dead keys; Android asks `KeyCharacterMap`; XKB reads libxkbcommon's state and the locale's compose table |
| The input recording already spells a key for a reader without the runtime | `flui_protocol::input_recording::KeyEvent` |

Where in a host does a key enter the journal, and in what form?

## Decision drivers

- One rule for every host, held at the seam (the window delivery), not six copies in six hosts.
- The window stream keeps one order: a key, the composition around it and the store locks it
  causes replay in the order the window delivered them.
- A replay on Linux CI needs nothing of the OS that produced the recording.
- Typed text is private by default (ADR-0215 §5).
- One spelling of a key for every reader: the driver reads both recordings.

## Considered options

1. A `key` row of the window stream, written by `WindowDelivery` as it hands the event to the
   window's handler, in the input recording's spelling.
2. Each host's raw key reading (the XKB keycode beside its keymap and modifier mask; `WM_KEYDOWN`'s
   parameters with the `WM_CHAR` burst; the `NSEvent` and `UIKey` fields; the Android `KeyEvent`
   with the `KeyCharacterMap` answer; the DOM `KeyboardEvent` fields), replayed through each
   host's decoder as a registry's readings are.
3. No native row: keys stay in the input recording, one level up (ADR-0215 §1).

## Decision

Chosen option: 1, because it journals every host's keys at the one place they all pass, in the
window stream's order, and replays anywhere.

- `journal::capture::Captured::Key(&KeyEvent)` is reported by `WindowDelivery::deliver` for each
  `PlatformInput::Keyboard` it hands the window's handler, as `CapturedCall::Ime` is for each input
  method event, in the order the handler receives them. A platform's follow-up for a key the seam
  answered early is recognized at dispatch and never delivered, a key queued behind a running
  method is journalled when the drain reaches it, and an input queued behind a close is dropped
  with the queue: none of them is journalled apart from its delivery, so a replay delivers what
  the live window did.
- The row is `codec::Row::Key { event: KeyEvent, redacted: bool }`, on the wire
  `native_recording::Row::Key { event: input_recording::KeyEvent, redacted }` with the tag `key`:
  the event's state, key, W3C code, location, modifiers, whether an input method was composing,
  and its time on the event timeline. A replay hands it to `ReplayTarget::key`.
- Under `Privacy::Redact` a key that types loses what it typed and the physical key and location
  that spell it under a known layout: a character's text becomes the replacement character, a
  dead key's accent goes, and for those and for a key an input method consumed (`Process`) or the
  platform could not name (`Unidentified`, which keeps its physical key), the code becomes
  `Unidentified` and the location `Standard`. The row is marked redacted, which a replay refuses
  (ADR-0215 §5). Any other named key, the modifiers and the time are kept. The input recording
  redacts a key by the same rule.
- The format's major version stays: a reader that predates the row refuses it as an unknown
  variant (ADR-0215 §3), never skips it. The agent protocol carries native lines to a driver
  (`flui_protocol::record`), so the row is a break of it: protocol 0.44 is listed in `BREAKING`,
  and an app speaking it refuses an older client (`ProtocolVersion::serves`).
- The tests that inject keys hold their journal against a checked-in recording: XTest on X11
  (`x11_xtest_keys`) and the scripted compositor's `wl_keyboard` on Wayland
  (`wayland_scripted_keys`), each compared without its times.

### Consequences

- Good, because every host, the headless one included, journals its keys with no host code, and
  a host added later journals them too.
- Good, because a device session's keys replay on the headless host in their order with its
  composition and store locks.
- Bad, because the journal holds the translated key, so a replay checks what the host delivered,
  not how it translated: a translation defect shows as a recorded key that differs from the
  expected one, and is fixed in the host's decoder tests.
- Bad, because a row holds no answer: whether the handler took the key, which decides the
  platform's default (a menu on F10, a beep), is not replayed against; the input recording's
  `Input` row holds it (ADR-0215 §1).
- Neutral, because a host whose translation is pure of the OS (UIKit's `translate_press`, the web
  host's `convert_keyboard_event`, XKB with its keymap text) can add a raw reading below this row
  later without changing it.

### Confirmation

- `captured_streams_replay_to_what_the_session_delivered`: keys interleaved with a composition are
  journalled and replay in order; a redacting capture loses what each key typed and its code,
  and its replay stops at the first redacted key.
- `a_capture_that_keeps_text_journals_each_key_as_delivered`: every state and location, the
  modifiers, a dead key and the composing flag are written and replay.
- `a_key_handed_over_during_a_dispatch_is_journalled_once`: a key queued behind a running
  method and its follow-up journal one row, and the replay delivers what the live window did.
- `a_key_queued_behind_a_close_is_not_journalled`: a key the window dropped with its queue at a
  close is not in the journal, and the replay does not deliver it.
- `a_redacted_key_loses_the_physical_key_that_spells_it`: under redaction each kind of key that
  types, a `Process` and an `Unidentified` key included, loses its code and location, and every
  other key is kept whole.
- `recordings_redact_text_titles_and_device_names_by_default` (`flui-testing`): the input
  recording writes no redacted key's text, accent, code or location.
- `xtest_keys_reach_the_focused_window` (golden `x11_xtest_keys`) and
  `a_key_through_the_wire_is_recorded` (golden `wayland_scripted_keys`): a live host's journal
  holds every key its window delivered, in order.
- `key_recordings_replay_on_the_headless_host`, `native_recordings_write_back_byte_for_byte`
  and `native_recordings_read_through_the_protocol_schema`: the goldens replay, write back byte
  for byte and read through `flui-protocol` alone.

## Pros and cons of the options

### 1. A row at the delivery seam

- Good, because one call site covers every host, and the row sits in the stream that orders it
  with the input method.
- Good, because the spelling is the input recording's, so a reader names a key one way.
- Bad, because the host's translation is not replayed.

### 2. Raw readings per host

- Good, because a replay would run each host's translation, as a registry's readings run the
  pointer assembly.
- Bad, because five host families read the OS while they translate: to replay, the row would hold
  each answer the OS gave (the drained characters, the key states, the character map's answer, the
  text system's commands), which is most of the translation, in six schemas.
- Bad, because an input method may take a key between its press and its delivery (X11's
  `key_held` and `key_typed`), so the reading alone does not say what the window got.

### 3. Keys only in the input recording

- Good, because nothing is added.
- Bad, because a native recording (a device run's, the driver's) stays without keys, and the
  window stream's input method rows lose the keys they interleave with.

Flutter records no platform key events; its tests synthesize each platform's raw key data with
`KeyEventSimulator` (`packages/flutter_test/lib/src/event_simulation.dart` at the pinned tag), so
what a real host delivered is never held against a test. Option 1 holds a live host's keys.

## More information

The rows and their tests are listed in `crates/flui-native/ARCHITECTURE.md` beside the other
window stream rows. The decision is revisited when a host's translation is to be replayed on
Linux CI, which adds option 2's reading for that host below the row.

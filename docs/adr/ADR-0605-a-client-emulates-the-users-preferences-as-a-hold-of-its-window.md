# ADR-0605: A client emulates the user's preferences as a hold of its window, over what the host reports, and an audit of larger text is composed from it

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0176](ADR-0176-presentation-animation-playback.md) (a window's clock, the other value a client sets for a window);
  [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md) (the input recording, which names no emulation);
  [ADR-0238](ADR-0238-flui-driver-protocol.md) §10 (the screen audit);
  [ADR-0342](ADR-0342-a-value-added-to-a-closed-union-breaks-the-agent-protocol.md) (why a kind of hold breaks the protocol);
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md) (a test is one `Tester` over a connection);
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md) (what a release binary links of the agent);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) §1 (the groups `emulation` and `audit`);
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §1 to §3 (leases and holds);
  [ADR-0536](ADR-0536-a-popup-is-a-subtree-of-its-window-drawn-on-a-surface-past-its-edge.md) (a popup is in the tree of its window)
- **Sources:** `flutter/flutter@ae9b586`, `ChromeDevTools/devtools-protocol@e954eeb`

## Context and problem statement

A screen that fits at the authored text size breaks for a user who doubled it: a row overflows, a label is
cut. WCAG 2.2 SC 1.4.4 asks that text grows to 200 percent without loss of content. `audit.screen` finds
such a defect with exact geometry, and only at the size the host reports now. A headless test may report
another size in the host's name, which no client of a running application can do, and nothing says from which
size on a defect holds. The same goes for a dark appearance, less motion and high contrast.

How does a client show a window as another user would see it, what stands over what where the host, the client
and the application all have a say, and who gives it back?

## Decision drivers

- A window runs on after its client: whatever the client set ends with the client, a killed one included.
- A host report that arrives meanwhile is not lost.
- The application's own policy is what a real user meets too.
- A release binary carries no agent.
- A report that was not made at a scale does not pass at it.
- One loop for a test, a script and a model.

## Considered options

1. A layer of the window, held by the driver's lease, and an audit composed over a connection
2. A cell for each preference, saved at the set and restored at the end
3. Reports in the host's name
4. No state: the handler lays the window out under another size and answers
5. An audit as a method of the application

## Decision

Chosen option: 1. The window keeps one value over its host's report and reads through it, so an end takes the
value away and has nothing to restore.

### §1. The layer and its order

`flui_runtime`'s `presentation::emulated::EmulatedPreferences` is one value of a presentation with four optional
fields: the text scale, the brightness, the motion preference and high contrast. A field left out is the
host's. The module names no type of the agent, so a release binary keeps an empty value (ADR-0402).

- **The order.** What the host says, then the emulation, then the application's motion policy
  (`MotionOverride`), then the root. An installed `TextSizingSource` is the host's read of its user's setting,
  size by size (Android and iOS install one), so it stands with the host's report and under the emulation.
  Under `MotionOverride::Full` an emulated `reduce` shows full motion, as it would for a real user.
- **One function sizes the text.** `effective_sizing` answers the emulated scale, else the installed source,
  else the reported scale, and every path that writes the root's sizing asks it: a report, a set, the
  installation of a source and its withdrawal. A source under an emulated scale keeps its service and its
  answers and sizes the text again at the end.
- **Nothing is restored.** A host report during an emulation is stored as at any other time. The fields the
  client did not set follow it at once, and the end shows the latest report. The brightness is an observation
  of the window that no snapshot of preferences keeps, so the layer keeps the host's under the emulated one.
- **The hold.** `Hold::Emulation` belongs to the driver's lease, of which a window has one, so there is no stack
  and no second writer. The lease records that it set the value and the presentation keeps which. Every end of
  the lease (ADR-0421 §2) takes it away in its own owner turn; a window that closes notifies nobody.
- **A panic in code the change notifies** goes on once the value, the clock's policy and the root are
  committed and the call is answered. The hold stands, and its end clears it.
- **A restart** composes a new runtime, whose windows emulate nothing. A reassemble keeps the runtime and with
  it the emulation.

### §2. The wire

```rust
// flui_protocol::emulation
pub struct TextScale(u16);               // hundredths, 0.02 to 64, a number in JSON
pub struct EmulatedPreferences {
    pub text_scale: Option<TextScale>,
    pub brightness: Option<Brightness>,
    pub motion: Option<Motion>,
    pub high_contrast: Option<bool>,
}
pub struct EmulationParams { pub window: WindowId, pub preferences: EmulatedPreferences }

EmulationSetPreferences = "emulation.set_preferences", Agent(window), Acts, touches emulation, Control,
    EmulationParams => window::Environment;
```

- **A set replaces the whole set,** and the empty one ends the emulation. A change of one field would need a
  third state for each, "leave it", and a client whose answer was lost would not know what stands.
- **The answer is the window's `Environment` as committed.** The window is unsettled before the answer leaves, so
  a `wait.settled` after it holds for the frame. `Environment::emulated` and `WindowHolds::emulated` answer the
  set; the other fields answer what the window was told, by the host or by the client.
- **A call refuses a field it does not know,** so a misspelled one does not end an emulation, and every value is
  checked before the first is written. An answer is read leniently, as every answer is.
- **An input recording and an emulation exclude each other:** a recording states what a runtime applied and has
  no row for an emulation, so its replay would lay out another screen. No recording starts while a window of the
  runtime is emulated, and a set is refused while one runs, both `busy` with the reason. One recording lets a set
  through: a driver's trace records the input beside the client's calls, and its replay sends the calls, the set
  among them. It says so as it starts the recording (`RecordParams::beside_calls`). That speaks for the calls of
  its own lease alone, so a set is refused while an observer, a client of another window or the application records.
- **Protocol 0.101 breaks 0.100:** `Hold` is a closed vocabulary (ADR-0342).

### §3. The audit of larger text

```rust
AuditTextScale = "audit.text_scale", Driver, Acts, plays emulation, Audit,
    audit::TextScaleParams => audit::AuditReport;

// flui_protocol::client
pub fn audit_text_scale(connection: &mut impl Connection, params: &TextScaleParams)
    -> Result<AuditReport, CallError>;
```

The loop is written once over `Connection`: `Tester::audit_text_scale` calls it, and the driver serves the row
with it, so `flui drive audit text-scale` and the tool `audit_text_scale` come from the table. For each scale,
the smallest first, it sets the scale over what the window emulated before, waits until the window is settled
for at most `settle_ms` (2000), and asks `audit.screen` for the rules a layout breaks as its text grows
(`AuditRule::LAYOUT`). The scales are 1, 1.5 and 2 where the call names none, and at most 8.

- **A scale counts where the frame read was laid out at it.** `AuditReport::text_scale` of `audit.screen` is the
  scale of the layout it read, and the loop compares it with the scale it set. A window that did not settle, and
  one that drew no frame since the set, as a hidden or minimised window does, is not judged at that scale, and
  the verdict is `cannot_verify` at best. Where the last frame of a hidden window already stands at the scale
  asked, that frame is the layout at it, and is judged.
- **`text_scales_not_checked` is a list of its own.** `not_checked` names a rule that did not run and why. A scale
  that was not judged leaves every rule open at that scale and none at the others, so an entry for each rule
  would say something false of the rules that ran.
- **A defect is told once, with the smallest scale that shows it** (`AuditFinding::text_scale`). It is one told
  before where the same element breaks the same rule in the same way in a box made at the same line, measures
  aside. A lazy list mounts other children at another scale, so a finding whose element is new stands for one of
  its kind, made at the same line, whose element is gone. Where no line is told both are kept: one defect told
  twice is seen, one swallowed is not.
- **A smallest scale is claimed only over scales judged whole.** Where a smaller one left findings out of its
  report, did not run the rule whole or was not judged, the finding has no `text_scale`, and its detail says at
  which scale it was found and that a smaller one is open.
- **What it found is given back by a call on every return,** an error's included, through
  `Connection::give_back`, which a driver makes even when its caller stopped waiting. A `Drop` would send over a
  connection during an unwind; a panic leaves the emulation to the end of the lease. The audit then waits, no
  longer than for a scale, until the window has drawn its own frame, so a screenshot after it shows the window as
  it was. A window that does not settle then, and a caller that stopped waiting (`Connection::is_withdrawn`),
  change nothing of the report; any other failure of that wait is the audit's, since nothing after it tells it.
- **A pass says that nothing mounted now, at the offsets the lists stand at, broke a rule at those scales.** It does
  not say that every text grew: one under a `MediaQuery` of its own and a `RichText` are sized by their author.

### Consequences

- Good, because a test asks for a user with larger text in one line, on every connection, and a model with one
  tool.
- Good, because no end, whatever its cause, can leave a window emulating or with a value older than its host's
  latest.
- Bad, because an emulated window cannot be recorded on its own, nor such a recorded one emulated.
- Bad, because a client whose window restarts has to set again.
- Neutral, because the text weight and the languages of a user are not emulated: they join as fields when
  someone needs them.

### Confirmation

| Rule | Held by |
|------|---------|
| The set is in the answer and in the next frame | `an_emulated_scale_is_in_the_answer_and_the_next_frame` |
| The end shows the host's latest report, for each field | `the_window_reads_its_hosts_latest_report_once_its_lease_ends`, `a_report_of_another_preference_shows_during_an_emulation` |
| The order | `an_emulated_scale_stands_over_an_installed_source`, `an_applications_policy_stands_over_an_emulated_preference` |
| One window, until it closes | `an_emulation_reaches_one_window_and_ends_with_it` |
| The hold is what its row says it leaves, and ends with its lease | `every_holding_row_leaves_what_its_change_says`, `a_lease_end_releases_every_hold_in_one_owner_turn` |
| A panic keeps one state | `a_panic_the_emulation_notifies_leaves_it_committed` |
| A refused set writes nothing | `a_refused_set_writes_nothing`, `a_recording_and_an_emulation_exclude_each_other` |
| The audit gives back what it found and waits for its frame, at three calls a scale | `the_audit_gives_back_the_set_it_found_on_every_exit`, `a_window_restless_once_given_back_keeps_its_verdict`, `the_window_shows_its_own_text_once_an_audit_is_over`, `a_scale_costs_three_calls`, `an_audit_its_caller_leaves_gives_back_what_it_found` |
| A scale that was not laid out is no pass | `a_scale_the_window_was_not_judged_at_is_no_pass` |
| Each defect once, at its smallest scale, and no scale claimed past an open one | `a_defect_is_told_once_at_the_smallest_scale_that_shows_it`, `a_defect_is_told_at_the_smallest_scale_that_shows_it`, `a_finding_past_a_scale_left_open_claims_no_smallest_scale` |
| On the pages of the gallery, 1200 and 390 px wide, nothing breaks a layout rule at twice the text but what the test lists with its reason | `no_page_breaks_a_layout_rule_at_twice_the_text` |
| A trace names the emulation of its own client alone, and its replay emulates | `a_recording_kept_beside_its_calls_stands_with_an_emulation`, `an_observers_recording_beside_its_calls_refuses_the_drivers_set`, `a_recording_beside_the_calls_of_another_window_refuses_a_set`, `a_replay_emulates_what_its_recording_names` |

## Pros and cons of the options

### 1. A layer held by the lease, and a composed audit

- Good, because the end is the absence of a value.
- Good, because the audit is one loop, and a client that leaves in the middle is a lease that ends.
- Bad, because every path that writes the root has to read through the layer; one function for each value holds it.

### 2. A cell for each preference, saved and restored

- Good, because it is the usual shape: Flutter's test values are cleared one by one
  (`flutter/flutter@ae9b586 packages/flutter_test/lib/src/window.dart:341`).
- Bad, because a report between the set and the end is lost at the restore, and what a killed client saved is gone.

### 3. Reports in the host's name

- Good, because a headless host has it already.
- Bad, because preferences belong to the owner of every window, and a report carries a revision: the host's next one
  overwrites the emulation or is dropped as older.

### 4. No state

- Good, because nothing is given back.
- Bad, because nobody sees the screen, layout runs outside a frame and differs from it for lazy children, and user
  code runs inside a handler of the agent.

### 5. An audit as a method of the application

- Good, because one call crosses the wire.
- Bad, because its loop waits for frames across owner turns, so the runtime would park a state machine, in every
  debug binary, for what a client does with three calls.

## More information

- The DevTools protocol sets a media feature as a pair of strings and a font size in pixels, and no command reads
  what is emulated or gives a font size back
  (`ChromeDevTools/devtools-protocol@e954eeb json/browser_protocol.json:11923`, `:24942`).
- WCAG 2.2, SC 1.4.4 Resize Text: <https://www.w3.org/TR/WCAG22/#resize-text>.
- Apple's audits of dynamic type judge the one size an application runs in:
  <https://developer.apple.com/documentation/xcuiautomation/xcuiaccessibilityaudittype>.

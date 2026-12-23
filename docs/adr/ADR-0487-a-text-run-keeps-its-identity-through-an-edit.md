# ADR-0487: A text run keeps its identity through an edit

- **Status:** Implemented (2026-12-22)
- **Date:** 2026-12-22
- **Supersedes:** [ADR-0204](ADR-0204-synthetic-semantics-nodes.md) §1 only for what makes a run the
  same run (its field, ordinal, start and text), and with it the refusal of a position into a run
  whose text changed
- **Related:** [ADR-0320](ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md)
  (the identity source, which never hands an identity out twice),
  [ADR-0214](ADR-0214-selection-area-text-runs.md) (the runs of static text, under the same rule),
  [ADR-0238](ADR-0238-flui-driver-protocol.md) (the test
  that runs a real screen reader)

## Context and problem statement

A field publishes its text as `TextRun` nodes, and a position in it is a run's identity and a
character index. ADR-0204 gives a run a new identity whenever its text, its start or its place
changes, so that an old position is refused rather than read in other text. Each letter typed
therefore ends every position taken in its line and in all the lines below it.

A screen reader takes a position in one call and asks about it in the next. NVDA 2026.3 reads the
caret after a key with UI Automation's `GetSelection`, then moves the ends of the range it was given.
An edit published between the two makes the second call fail with `UIA_E_ELEMENTNOTAVAILABLE`, which
ends the key's script before it speaks. A run of the real NVDA over the scenario app's form logged that
twice for the Enter key, and in the next run NVDA said nothing of an erased letter. When does a run
stop being the run it was?

## Decision drivers

- A position held across an edit stays answerable. Microsoft asks it of a provider: text changes "are
  reflected in the associated text range"
  ([Lifetime of a Text Range](https://learn.microsoft.com/en-us/windows/win32/WinAuto/uiauto-about-text-and-textrange-patterns)).
- A position in a line the edit did not touch still names that line's text, above the edit and
  below it.
- The rule needs what every publisher has, the runs before and after: a custom painter's field and a
  paragraph know no edits.
- A pass over an unchanged field allocates nothing for the comparison.

## Considered options

1. A run is its text, its start and its place (ADR-0204).
2. A run is its place: line and position in the line.
3. A run is matched with the runs published before by a diff of their texts, and the edited ones
   between equal ones are paired one for one.
4. A run follows the edits themselves, reported by the text's owner.

## Decision outcome

Chosen option: "a run is matched with the runs published before", because it is the only one that
keeps a position both answerable in the edited line and right in every other.

`flui-rendering` keeps each field's runs as last published, each a text and its identity
(`TextRunIdentities`). A pass compares them with the runs the field has now:

- from the first run on, and from the last run back, runs with the same text keep their
  identities, wherever they start now;
- between them, a run whose text stands once before and once now keeps its identity (of these, the
  most that come in the same order in both), and the runs between two such are matched in the same
  way, eight levels deep: Cohen's patience diff. A log that drops its first line as it takes a new
  last one, or a word replaced in many lines, leaves every other line itself;
- where no run stands alone, the runs left are the edited ones: they give their identities in order
  to the runs that took their place;
- a run left over on the new side takes an identity from the source, and one left over on the old
  side gives its own back.

An inbound `SetTextSelection` names the runs the text has now. A position taken before an edit of its
line is the same character index of that line after it. One in a run that is gone is refused as
before (`ActionDecodeError::InvalidTextPosition`), and so is one past the end of a field's line; a
document reads that one as the line's end (`SemanticsOwner`'s decoding of a document selection).

### Consequences

- Good, because a screen reader's call that crosses a published edit is answered.
- Good, because a line added or removed leaves the positions in all other lines where they were.
- Good, because an unchanged run is compared in place, where the old key copied its text each pass.
- Bad, because a selection an assistive technology asks for in the frame of an edit to the same line
  can land some characters off, where it was refused. Win32's `EM_SETSEL` and AT-SPI's
  `SetCaretOffset`, whose offsets carry no version, have the same frame.
- Bad, because AccessKit still refuses a held position that is past the end of a run the edit
  shortened (`WeakRange::upgrade` in `accesskit_consumer` 0.39 checks the index, and clamps only the
  published selection): a letter erased from the end of a line can still go unsaid
  ([gaps](../gaps.md#accessibility-bridge-fidelity-properties-and-announcements)).

### Confirmation

- `a_run_keeps_its_identity_through_an_edit` in `crates/flui-rendering/tests/semantics_assembly.rs`:
  for each kind of edit, which old run each new one is; `a_run_that_left_comes_back_as_a_new_one`
  and `a_field_that_left_gives_its_identities_back` beside it.
- `a_position_a_screen_reader_holds_outlives_an_edit` in `crates/flui-widgets/tests/editable_text.rs`,
  through the consumer the platform adapters read.
- `nvda::a_form_is_filled_in_by_ear` in `crates/flui-driver/tests`, by the real NVDA, which logs each
  script an error ended.

## Pros and cons of the options

### A run is its text, its start and its place

- Good, because an old position never lands on other text.
- Bad, because every edit ends the positions of the line it is in and of all lines below it, between
  two calls of a reader that has done nothing wrong.

### A run is its place

What Parley does: it finds a run's node by its line and its position in the line, and reuses it when
only the text changed
([parley 0.9 `accessibility.rs`](https://docs.rs/crate/parley/0.9.0/source/src/layout/accessibility.rs)).

- Good, because it needs no memory of the text.
- Bad, because a line added above moves every position below it to another line's text, silently.

### A run is matched with the runs published before

- Good, because it keeps the edited line answerable and every other line exact.
- Neutral, because lines rewrapped by an edit are paired in order, so a position in one of them is as
  near as its place.
- Neutral, because between two edits in one pass, lines that repeat with none that stands alone among
  them are paired by their place, so a position held in one can name a line with other text.
- Bad, because the last published text of each field is held once more while semantics is on, as it
  was under ADR-0204.

### A run follows the edits themselves

- Good, because a position could move by characters within its line.
- Bad, because AccessKit's positions are held by the adapter, which would not hear of it: only the
  run's identity is the publisher's.
- Bad, because every publisher of text would report its edits, custom painters and static text
  included.

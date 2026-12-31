# ADR-0595: A held press is told to the tap a release would run

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §3 only where a
  contact that is down and not yet rejected is a source of `Pressed`
- **Related:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (who owns a contact, unchanged),
  [ADR-0593](ADR-0593-a-well-owns-its-ink-and-its-interactive-node-paints-it.md) (who paints the
  ink, independent of this record)
- **Sources:** `flutter/flutter@fd84ba6db81a` (3.50.4),
  `packages/flutter/lib/src/material/ink_well.dart`; `androidx/androidx@94eefebd8ad8`,
  `compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/Clickable.kt`,
  read 2026-12-30

## Context and problem statement

A button in a row that opens a page, held for longer than 100 ms, lights the button and the row. A
release runs the button alone. The tap recognizer tells its press (`on_tap_down`) at its win or, while
the arena is undecided, 100 ms after the Down, and every tap on the route is undecided then. A quick
tap is right already: the outer tap has lost before its 100 ms.

`Pressed` of ADR-0322 §3, the wave of a Material well and the fade of a `CupertinoButton` all follow
that callback, so each shows the press on both controls. Which control shows a held press?

## Decision drivers

- What a user sees pressed is what a release runs.
- One rule for every detector: a Material well, a Cupertino button, a link in a row, an application's
  own `GestureDetector`.
- Nothing is asked of the way a widget is written, and a control needs no knowledge of what is around
  or inside it.
- No cost to a contact that has one tap on its route.

## Considered options

1. The arena answers it: a tap whose press timeout elapses asks whether a release would go to a member
   ahead of it.
2. The first set to take the Down is recorded on the contact, and the others read the record.
3. Each control tells the control around it that it is pressed, as Flutter's ink wells do.
4. The nearest detector consumes the Down, as Compose's `clickable` does.

## Decision

Chosen option: 1. The arena already holds the answer: a released contact goes to its first competitor
in route order, and a long press or a drag that did not start has withdrawn by then.

### §1 A tap asks before it tells an undecided press

A member that a release makes the winner joins with `ArenaMembership::winning_on_release`: the tap and
the tap-and-drag of `flui-interaction` do. A double tap says it of its second press alone, once that
press is admitted. When a tap's press timeout elapses with the arena undecided and such a member
competes ahead of it, the tap tells nothing. It is told at its win, if it comes to one, with the up and
the tap as for any press that is won late.

A nearer long press or drag alone, and the first press of a nearer double tap, do not say it, because
they leave the contact to the tap behind them: that tap would run, so that tap shows the press, and
hears a cancellation if the nearer member takes the contact. A tap of two or more fingers does not say
it either, so a tap behind it still shows its press while all the fingers are down.

The answer is read when the timeout elapses and is not watched after. Where the nearer tap leaves later
without the arena being decided, the tap behind it shows its press at the win.

What each control does with a release is not changed. An `InkWell` with a long press alone still takes
the tap from the control around it and runs nothing, and it is the one that shows the press.

### §2 `Pressed` follows it

In ADR-0322 §3 the node's own contact counts as a source of `Pressed` from the tap's down to its up or
cancellation, so a control whose tap was told nothing is not pressed. The holds a control takes with
`hold_pressed`, and an activation without a contact, are as they were.

### §3 `on_tap_down` of an outer detector

An application's detector around another that would run the tap hears no `on_tap_down` for a press held
on the inner one. In Flutter it does, followed by a cancellation. What observes every contact is a
`Listener`.

### Consequences

- Good, because one rule in one place covers every control of both design systems and an application's
  own.
- Good, because it holds for a nearer tap that is not a control: selectable text or a link in a row.
- Good, because the cost is one flag in an admission and, for a press still undecided at its timeout, one
  look at the arena. A tap alone on its route wins before that.
- Bad, because an application that read `on_tap_down` of an outer detector as "a finger is down inside
  me" has to use a `Listener`.
- Bad, because a long press of an outer control, held on a button inside it, runs without that control
  having shown a press: the button showed it.
- Neutral, because a third party's recognizer that wins on a release says so itself; one that does not
  leaves both presses shown, as today.

### Confirmation

- `a_held_press_is_told_to_the_tap_a_release_would_run` (`flui-interaction`): a nearer tap, a nearer tap
  that leaves, a nearer tap-and-drag and a nearer long press;
  `a_held_second_press_of_a_double_tap_is_told_to_no_tap_behind_it`.
- `ink_ripple::a press shows on the inner of two wells` (`flui-material`): one wave and one `Pressed`,
  on the inner well and beside it.

## Pros and cons of the options

### 1. The arena answers it

- Good, because the order that decides who runs is the order that decides who shows: they cannot
  disagree, but for the tap of several fingers §1 names.
- Bad, because the arena learns one fact about a member that only this question reads.

### 2. The first taker is recorded on the contact

- Good, because it is one write per contact.
- Bad, because a second record of who is first can disagree with the arena: a long press alone takes
  the Down as a press (`DownTake::Press`) and leaves the release to the tap behind it.
- Bad, because the record outlives the member: a nearer tap that has left still silences the others.

### 3. Each control tells the control around it

- Good, because no recognizer changes: `_ParentInkResponseProvider` in Flutter (`ink_well.dart:867-880`,
  `:1167`).
- Bad, because it holds for ink wells alone, so each control or detector of another kind needs it again.
- Bad, because it withholds the wave and not the callback, so whatever else follows the callback still
  shows the press.

### 4. The nearest detector consumes the Down

- Good, because the outer control does not take part at all (`Clickable.kt:881`, `:930`).
- Bad, because taps, long presses and drags on different targets share a contact through the arena, and
  a consumed Down ends that: a row that is long-pressed through its button would no longer be.

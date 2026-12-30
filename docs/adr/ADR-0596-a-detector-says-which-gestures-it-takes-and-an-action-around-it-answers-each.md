# ADR-0596: A detector says which gestures it takes, and an action of the element it is on, or of one around it, answers each

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0216](ADR-0216-gesture-alternatives.md) (behavioural widgets take `GestureAlternatives`; detectors say nothing);
  [ADR-0238](ADR-0238-flui-driver-protocol.md) §10 (the audit's rules);
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md) §5 (one instrument for each claim)
- **Sources:** `dequelabs/axe-core@a2d21d2`, `google/Accessibility-Test-Framework-for-Android@c65cab0`,
  `flutter/flutter@ae9b586` (3.50.1), read on 2026-12-29

## Context and problem statement

WCAG 2.2 asks that what a path or several fingers do can be done by one pointer without a path (2.5.1), that a drag has a
way without one (2.5.7), and that all of it works from the keyboard (2.1.1). ADR-0216 holds behavioural widgets to
that by a required argument. The mechanism under them does not: an application writes
`GestureDetector::new().drag(…)` and says nothing.

A detector publishes its tap as `click` and its long press as `show_context_menu`, and nothing for a drag, a pinch, a
double tap, a secondary tap or a force press. The audit named two rules it did not run, `no_alternative` and
`alternative_differs`. Every recognizer of a window is delivered through a handler of the lane, a listener's or a text link's, which is
already asked a pure question between frames (`PointerTargetHandler::claims_press`).

Where does the fact "this detector takes a drag" live, what answers it, and is the second rule worth building?

## Decision drivers

- The rule runs at the end of every test, so a finding on a correct widget costs more than a hole it misses.
- The frame path pays nothing, and no published tree changes shape.
- One seam for `GestureDetector`, `RawGestureDetector`, `Listener` and `Node`, headless included.
- What an application says to be spared is narrow, and stands where the gesture does.

## Considered options

- **The fact:** (A1) a registry in the gesture arena; (A2) a field of the semantics configuration; (A3) the pointer
  target's handler, asked when a screen is audited; (A4) a required argument of `drag`, `transform` and the other slots.
- **The match:** (B1) any action at or above; (B2) the kind of gesture against the kind of action, up to where a scroll, a
  dialog or a popup begins; (B3) the detector names its answer.
- **The waiver:** (W1) `Semantics::controls` of the thing gestured on, or an attribute of the semantics; (W2) the detector's own word.
- **The second rule:** (C1) perform the gesture, reset the application, perform the action, compare; (C2) delete it.

## Decision

Chosen: A3, B2, W2, C2.

**§1. The fact is the recognizer's own, asked when a screen is audited.** `flui_foundation::PointerGestures` is a set.
`GestureRecognizer::gestures` has no default, as `takes_down` has none: a custom recognizer cannot be mounted without saying
what it takes. It reads the configuration, not the gesture under way. The audit asks in turns: the pipeline for the targets the last
frame shows, then their handlers with the pipeline borrowed by nobody, since a recognizer may be the application's, then the
pipeline again for the elements. Raw callbacks (`Listener::on_pointer_move`) are not recognizers and are not read.

**§2. A gesture is answered by its kind, on the way from its element to the root.** The table is in
`flui-semantics`' `audit/gestures.rs`. Three rules keep it from passing what it is for:

- a scroll answers a drag along its own axis alone, by its scroll actions or its position: a view without an end has no position, and one whose
  content all shows offers no action;
- the slider that stands for a scroll view's position answers nothing: it wraps every list and offers `increment`;
- an action around a scroll view, a dialog or a popup says nothing of a gesture inside it, but for a scroll along its axis: "Back" on a page is not
  another way to swipe a row.

The element is the one the detector holds and nothing beside it, else the nearest around it. A disabled one is spared, unless the detector holds it and is itself live. So is one no pointer comes to: the
hit test at the centre of what shows of it, and at four points around that, does not end on it. It is asked last, for what would be a finding.

**§3. The detector says when a gesture is not its to answer for**, on `GestureDetector`, `RawGestureDetector` and `Listener`, for
that detector and for nothing in or around it:

- `essential_gestures("freehand drawing")` is WCAG's exception for a gesture that is the point;
- `gestures_offered_by("the menu button")` names what else on the screen does the same. An audit takes the word. The strip a
  drawer is swiped open from says so of the control the page draws, the strip a page is swiped back from of the way back the page draws or the window's Back,
  a scroll bar of its view, and a selection's handle of the text, which sets a selection.

A widget of the framework whose recognizer stays mounted while its owner passes over it says so live, inside the crate: a zoom
view with scaling off, the drag of a list's only row.

The framework puts no custom action on a container of its own to answer a gesture: iOS reads a node with an action as a leaf, so
the content in it would be out of reach. An open drawer is closed by its scrim, a button beside the panel.

**§4. `alternative_differs` is deleted**, with the method planned for it, `audit.alternatives`. An application has no reset, a gesture nobody chose
deletes and sends, and what changes in the tree is not only the gesture's doing (a clock, a toast, the focus). Whether two ways do the
same stays where a model is known: every path of a behavioural widget performs one command (ADR-0216 §3), and
`flui-testing`'s `assert_gesture_alternatives` compares a typed model for each.

### Consequences

- Good, because a drag nothing else does fails the test that shows it, and `audit.screen`, `flui check` and an exploration name it on a running
  application.
- Good, because the cost is one walk of the render tree when an audit is asked, and hit tests for what would be findings.
- Bad, because a kind answers a kind, not an effect: a drag on a slider that does something other than set its value passes, and so does a
  swipe across a pager that scrolls on the same axis.
- Bad, because `gestures_offered_by` is believed: a drawer whose page draws no control that opens it passes, and so does a page
  swiped back that draws no way back where the system has none, as on iOS ([gaps](../gaps.md)).
- Bad, because the rule reads what a node offers, not what the platform hands to a reader: a custom action and a context menu
  answer a gesture, and no adapter routes either yet ([gaps](../gaps.md)). A key, a menu and the driver reach them.
- Bad, because a drag an application makes of raw moves is not seen.
- Neutral, because a recognizer written before this does not compile until it names its gestures.

### Confirmation

`every_recognizer_names_the_gestures_it_takes` (`flui-interaction`), the tables of `flui-semantics`' `tests/gestures.rs`, `a_gesture_without_another_way_is_found_and_one_with_it_is_not` over real widgets
(`flui-widgets`), the end checks of every test of the catalogs and of the gallery, and the schema's test for the removed name.

## Pros and cons of the options

- **A1.** Bad, because the arena knows a recognizer only while a contact is contested.
- **A2.** Bad, because a detector with a drag alone then forms a node, which changes the published tree, and every assembly pays for it.
- **A4.** Good, because the compiler holds it. Bad, because each behavioural widget is asked again for what ADR-0216 took.
- **B1.** Bad, because the scroll view above answers every swipe in it. **B3.** Bad, because it is a second statement nothing checks against the tree.
- **W1.** Bad, because `controls` says "shows or hides": the header of a disclosure would answer for all in its panel. An attribute above the
  detector silences a page in one line.
- **C1.** Bad, because it performs gestures nobody chose in a live application, and cannot tell a difference from noise.

## More information

- No tool found automates 2.5.1 or 2.5.7: axe-core has rules for 2.5.3 and 2.5.8
  (<https://raw.githubusercontent.com/dequelabs/axe-core/HEAD/doc/rule-descriptions.md>), the Android framework's preset has 14 checks and none of a
  gesture, Flutter has four guidelines, of tap targets, their labels and contrast
  (`flutter/flutter@ae9b586 packages/flutter_test/lib/src/accessibility.dart:785-824`).
- The criteria and their exception: <https://www.w3.org/WAI/WCAG22/Understanding/pointer-gestures>,
  <https://www.w3.org/WAI/WCAG22/Understanding/dragging-movements>.
- Groundhog performs each action by touch and by an assistive service and compares: <https://seal.ics.uci.edu/projects/groundhog>.

# ADR-0485: A field of many lines is the one field, given its lines as a value, and scrolls inside its own layout

- **Status:** Implemented (2026-12-22)
- **Date:** 2026-12-22
- **Revised:** 2026-12-31: widget confirmation scenarios run directly in `crates/flui-widgets/tests/editable_text_lines.rs`.
- **Supersedes:** [ADR-0030](ADR-0030-platform-text-input-ime-capability.md) §6 for its last item only
  (the composing geometry of a field of one line)
- **Related:** [ADR-0352](ADR-0352-a-text-field-asks-the-input-method-in-one-value-and-acts-on-its-enter-key-itself.md)
  (the Enter key's action, which this record gives a second answer),
  [ADR-0090](ADR-0090-ime-pull-text-store-contract.md) (the text store, whose status says how many
  lines the field takes), [ADR-0209](ADR-0209-nested-scroll-connection.md) (the scroll
  sequences a field takes part in)

## Context and problem statement

`EditableText` holds one line on every host. The parts under it do not need that: `TextPainter` wraps
and answers carets on any line, the text store speaks of ranges, and every host reads
`TextStoreStatus::single_line` and delivers Return as the Enter key. What is missing is above them:
a height that follows the text, a vertical scroll that keeps the caret in view, keys that move by
line, and a rule for what Enter does. How does an application ask for a field of many lines, and
which part of the framework owns its scroll?

## Decision drivers

- One field: the text store, the selection handles, the menu and the semantics have one
  implementation, so a defect fixed for one line is fixed for many.
- An invalid configuration does not compile or has one meaning: a least above the most, a field that
  both fills its pane and counts its lines, a password of three lines.
- The frame that paints an edit paints its caret in view. A scroll done after layout shows the caret
  outside the field for a frame.
- The keys follow the platform's own text views, not one table for all.
- A finger scrolls the text it lies on; a mouse selects it.

## Considered options

1. A value on the one field, `FieldLines`, and a scroll position the field's own layout corrects.
2. A second widget for text of many lines.
3. Three settings on the one field: a least, a most and a flag to fill.
4. An editor that lays out one paragraph at a time and only near the viewport.

## Decision

Chosen option: 1. It is the only one that adds no second field and leaves no contradictory setting,
and the layout under it can change without a change to what an application writes, as
[ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
changed it.

### §1. The lines are one value

```rust
pub struct FieldLines(/* private */);
impl FieldLines {
    pub const ONE: Self;
    pub const FILL: Self;
    pub fn many(lines: impl RangeBounds<u32>) -> Self;
}
EditableText::new(controller, focus).lines(FieldLines::many(3..=8))
```

- `ONE`, the default, scrolls sideways and takes no line break: a paste and assistive technology
  lose theirs.
- `many(least..=most)` wraps at the field's width and is as tall as its text between the two bounds;
  past the most it scrolls vertically. A bound that contradicts the other counts as it, so every
  range has a meaning.
- `FILL` takes the height it is offered, and is as tall as its text where the offer has no end.
- An obscured field is a field of one line whatever it asks for.
- `RawTextField`, `RawTextFormField` and the Material fields forward the value whole.
- A `\r\n` or `\r` that comes in from outside is stored as `\n`, so one Backspace removes a break.

### §2. The field scrolls inside its own layout

`RenderEditable` reads a `ScrollPosition`, sideways in a field of one line and down the lines in one
of many, and corrects it in `perform_layout`, by the least that shows the caret, in the pass that
placed the caret. It does so when the caret or the text changed, and when a relayout would push a
caret out of view that was in it; a caret the user or a focused chip (ADR-0452 §11) scrolled away
from stays away. While a field does not take input, one of many lines corrects nothing, and one of a
single line shows a caret or a text that changed and corrects nothing at a relayout.

The widget puts a `Scrollable` around a field of many lines for the finger, the trackpad and the
wheel. That scrollable is part of the control: it takes no focus and publishes no scroll node of its
own. At its end the field leaves the wheel to the scrollable around it.

A press or a drag of the mouse that selects a paragraph leaves the caret past its break. When only
that is below the last line the field shows, the field of many lines does not scroll to it, so the
text stays under the pointer.

Focus that comes from the keyboard or from the program shows the caret. Focus from a press in the
field moves no text: the finger is on a line, and that line stays under it.

### §3. A finger scrolls, a mouse selects

In a field of many lines a touch places the caret when it lifts, within a tap's reach of where it
went down; past that reach it scrolls. A touch that stops a fling places no caret. A mouse, a pen
and any contact in a field of one line keep their behaviour: the press places the caret and the move
selects.

### §4. Enter breaks the line where the key has no other meaning

| `EnterAction` | Enter | Shift+Enter |
|---|---|---|
| `Default` | a line break | a line break |
| any other | submits, then acts as ADR-0352 §2 says | a line break |

Ctrl+Enter and Cmd+Enter are left to the shortcuts above the field. A line break is an edit:
`on_changed` hears it and `on_submitted` does not. In a field of one line Enter submits, as before.

### §5. The line keys follow the platform

| Key | macOS, iOS | elsewhere |
|---|---|---|
| Up, Down | a line, keeping the x of the first step; past the last line, and in a field of one line, the text's end | the same; past the last line Android goes to the text's end and the others stay |
| Page Up, Page Down | scroll a page; with Shift, select by a page | move the caret by a page |
| Home, End | scroll to the text's end; with Shift, select to it | the line's end; with Ctrl, the text's |
| Cmd+arrow | the line's end, the text's end | |
| Option+Up, Option+Down | the paragraph's end | |
| Ctrl+Up, Ctrl+Down | | the paragraph's start, or the one on that side of it |

A caret at a soft wrap has two places on screen, so the controller keeps the caret's affinity: End
stays on the line it was pressed in.

### Consequences

- Good, because the store, the handles, the menu, the obscuring and the semantics of a field of many
  lines are those of a field of one line, and the store conformance kit runs over both.
- Good, because no host changed: each already read `single_line` and delivered Return as Enter.
- Good, because a scroll builds and lays out nothing.
- Good, because without assistive technology a key press costs what the field shows, whatever the length
  of its text: the field lays out and paints the blocks of lines a key touches
  ([ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)).
  What still reads the whole text runs over its bytes (§6 there), and the Android and Web hosts take it
  whole ([gaps](../gaps.md#a-field-of-many-lines-describes-its-whole-text-on-every-edit)).
- Bad, because a screen reader costs more: with semantics on, the field lists a run for every line at
  each key, and publishes again the ones it moves ([gaps](../gaps.md#a-field-of-many-lines-describes-its-whole-text-on-every-edit)).
- Neutral, because a touch focuses the field as it goes down, as in a field of one line, so a finger
  that scrolls the page from a field focuses it.

### Confirmation

- `FieldLines` holds a private enum, so no other combination of bounds exists; `is_one` is the only
  question a host or a widget asks of it.
- §1 and §2 in the render object: the rows of `crates/flui-objects/tests/harness/editable_lines.rs`,
  the growth between the bounds, the least scroll that shows the caret in the frame that moved it,
  the caret left behind, and a field that turns from one line to many while mounted.
- §1 to §5 through the widget: `crates/flui-widgets/tests/editable_text_lines.rs`,
  one scenario per rule above, the platform
  rows of §4 and §5 among them; `each_platform_reads_the_line_keys_its_own_way` holds the key table.
- The scroll that builds and lays out nothing:
  `a_mouse_selects_across_lines_and_a_wheel_scrolls`.
- The store: `an_editable_text_of_many_lines_conforms_to_the_kit` and
  `the_input_method_finds_a_character_on_its_line`.
- The Material fields: `a_field_of_many_lines_stands_tall_and_takes_breaks`.
- An on-screen keyboard's Return in such a field has run on no device; `docs/platform-parity.md`
  tracks the text input of each host.

## Pros and cons of the options

### 1. A value on the one field

- Good, because a range of lines is what a designer states ("three lines, eight at most").
- Bad, because the field's render object scrolls along two axes, sideways for one line and down the
  lines for many, though by one `ScrollPosition`.

### 2. A second widget

SwiftUI has both: `TextEditor`, and a `TextField` with a vertical axis whose `lineLimit` takes a
range ([lineLimit](https://developer.apple.com/documentation/swiftui/view/linelimit(_:)-251ko)).

- Good, because an editor could drop what a form field needs.
- Bad, because the store, the handles and the menu exist twice, or a third type holds them for both.
- Bad, because a message field that grows from one line to six belongs to neither.

### 3. A least, a most and a flag

Flutter 3.50.1 (`minLines`, `maxLines`, `expands` on `EditableText`, `editable_text.dart:950-959`) and
Compose
([`TextFieldLineLimits.MultiLine(minHeightInLines, maxHeightInLines)`](https://composables.com/jetpack-compose/androidx.compose.foundation/foundation/classes/TextFieldLineLimits.MultiLine/api.md)).

- Good, because it is what most application authors know.
- Bad, because the settings contradict each other: Flutter asserts at run time that the least is not
  above the most, that an expanding field gives neither, and that an obscured one has one line.
- Bad, because in Flutter the caret is brought into view after the layout, by a post-frame callback
  that scrolls (`editable_text.dart:4618`).

### 4. One paragraph at a time

CodeMirror 6 draws the lines near the viewport and estimates the height of the rest
([system guide](https://codemirror.net/docs/guide/)); cosmic-text 0.19 keeps a buffer as a list of
paragraphs and shapes them until the view is full
([`Buffer::shape_until_scroll`](https://docs.rs/crate/cosmic-text/latest/source/src/buffer.rs)).

- Good, because an edit costs the paragraph it is in, whatever the length of the text.
- Bad, because every query of `TextPainter` and of the text store (rects, carets, selection boxes,
  words) then answers across paragraphs, and the height of a text no one has scrolled through is an
  estimate a scroll bar has to correct.
- Bad, because Parley 0.14 has no such layout: its own `PlainEditor` lays the buffer out whole on
  each edit (`src/editing/editor.rs`, `replace_selection`). FLUI would own it, below `TextPainter`.

[ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
takes the good half, the cost of an edit, and leaves the estimates.

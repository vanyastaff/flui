# ADR-0423: A control's state colours are read at paint

- **Status:** Proposed
- **Date:** 2026-12-08
- **Related:** [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §3 (the
  states this record reads at paint), [ADR-0013](ADR-0013-render-object-attach-self-dirty-handle.md) (a render object's
  self-dirty handle), [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (a
  notifier commits, then calls)
- **Sources:** `flutter/flutter@3.50.1` (`ae9b586f34a8443573f82ef57c3bf914a908cbf7`),
  `androidx/compose` 1.9 (`ButtonColors`, draw-phase state reads)

## Context and problem statement

ADR-0322 §3 makes a control's interaction states one `WidgetStatesController`, a `Listenable`
whose value a render object can read at paint. Only `InkWell`'s state layer does. Every other
catalog control listens to its controller and rebuilds on each change, then resolves its style at
build:

| Control | Listener that rebuilds | Resolved at build |
|---|---|---|
| M3 buttons, `packages/flui-material/src/button_style_button.rs` | `states.listen` in `create_state` | background, foreground, overlay, shadow, surface tint, elevation, padding, sizes, shape, text style, cursor |
| `checkbox.rs`, `radio.rs`, `switch.rs`, `floating_action_button.rs` | the same | fill, check, thumb, track and outline colours |
| `input_decorator.rs` | a hover listener | the decoration |

One hover over a button rebuilds its `Material`, `DefaultTextStyle`, `IconTheme`, padding and
constraints on the way in and again on the way out, and a press twice more. Flutter 3.50.1 does the
same (`_ButtonStyleState` calls `setState` from its states controller,
`packages/flutter/lib/src/material/button_style_button.dart`). Compose reads `ButtonColors` as
`State<Color>` in the draw phase, so a press recomposes nothing; SwiftUI rebuilds the style's body
from `configuration.isPressed`.

What the code already offers: `RenderPhysicalShape`'s colour, shadow colour and elevation setters
are paint-only (`crates/flui-objects/src/proxy/physical_model.rs`); `TextPainter::paint` takes the
root colour at paint and passes it to `Canvas::draw_paragraph`
(`crates/flui-painting/src/text_painter/paint.rs`), so recolouring a label needs no relayout; a
render object subscribes a `Listenable` to its invalidation handle through `RenderSubscription`
(`crates/flui-objects/src/subscription.rs`), as `RenderCustomPaint` does for a painter's repaint.

The question: which of a control's state-dependent properties are read at paint, what carries a
paint-time colour to the label's text and icon, and when does a state change still rebuild?

## Decision drivers

- A hover or a press of a catalog control builds nothing and allocates nothing; it repaints the
  render objects whose colours changed.
- A state that changes layout or semantics still reaches the build, and only that state.
- An application's `ButtonStyle` keeps its shape: a `WidgetStateProperty` per field, resolved by
  the framework.
- The label's colour stays one value a `Text` or `Icon` inherits, as `DefaultTextStyle` and
  `IconTheme` carry it now; a span or icon that names its own colour keeps it.
- No offscreen layer per control.
- The frame path stays synchronous; the reader runs no user code with a borrow held (ADR-0287).

## Considered options

1. **Rebuild on every state change** (status quo, Flutter's shape).
2. **Live paint values**: a render object takes a `LivePaint<T>` (a listenable and a read) for
   each state-dependent colour and elevation, reads it in `paint` and subscribes it for repaint;
   the label's colour reaches `RenderParagraph` and `RenderIcon` as a live foreground that
   replaces the root colour at paint.
3. **A colour filter over the label**: the control draws its label through a `srcIn` colour
   filter layer set to the resolved foreground.
4. **Paint-phase signal reads**: render objects read FLUI's signals in `paint`, and the reactive
   graph tracks those reads as Compose's snapshot system tracks draw-phase reads.

## Decision

Option 2.

1. **`LivePaint<T>`.** `flui_painting::live::LivePaint<T>` holds an `Rc<dyn Listenable>` and an
   `Rc<dyn Fn() -> T>`; `LivePaint::fixed(value)` has no listenable. `get()` reads the current
   value. It lives in `flui-painting`, below the render objects, so it names no widget type.
   `flui_widgets::widget_state::WidgetStateProperty::live(&self, &WidgetStatesController)`
   builds one whose listenable is the controller and whose read resolves the property against the
   controller's value: a pure function of a `u16`, so `get()` runs no application callback except
   a `WidgetStateProperty::Resolver` the application wrote, which is called with no borrow held.
2. **The render objects that read them.** `RenderPhysicalShape` takes `LivePaint<Color>` for its
   colour and shadow colour and `LivePaint<f64>` for its elevation; `RenderParagraph` and
   `RenderIcon` take an optional `LivePaint<Color>` foreground. Each subscribes its live values to
   its invalidation handle on attach with `RenderSubscription` (impact `PAINT`) and closes them on
   detach, as `RenderCustomPaint` does. A setter that receives a `LivePaint` built from the same
   listenable and property does nothing; another one resubscribes.
3. **The label's carrier.** `DefaultTextStyle` and `IconTheme` gain an optional live foreground
   beside their style, inherited like the style. `Text` and `Icon` hand it to their render object
   when their own style names no colour; the paragraph paints with it as the root colour, so a
   span that names its own colour keeps it, and a `Text` with its own colour is untouched. The
   `LivePaint` is created once per control state, so its identity does not change on a hover and
   the inherited dependants do not rebuild.
4. **What stays at build.** Padding, sizes, shape, side width, text style other than colour, and
   the mouse cursor are resolved at build. The control's listener resolves those layout fields
   for the new states and schedules a rebuild only when one resolves differently, or when
   `Disabled` changes (semantics, cursor and the node's switches read it, ADR-0322 §2). M3's
   defaults vary none of the layout fields by state, so their hovers and presses build nothing.
5. **Order of the families.** `ButtonStyleButton` first, then checkbox, radio, switch, the FAB and
   the input decorator, each in its own change; the gap bullet of ADR-0322 §3 in `docs/gaps.md`
   names the families left until the last one lands.

### Consequences

- Good, because a hover or a press repaints one `RenderPhysicalShape` and the label's paragraphs
  and builds nothing, as Compose does and Flutter does not.
- Good, because the application's `ButtonStyle` and `WidgetStateProperty` keep their shape.
- Bad, because `DefaultTextStyle` and `IconTheme` carry a second colour channel beside
  `TextStyle::color`, which a reader of either has to know about.
- Bad, because a `Resolver` property runs at paint, so a slow resolver costs paint time instead of
  build time.
- Neutral, because a layout-affecting state style (a padding that grows on hover) still rebuilds,
  as it must.

### Confirmation

- A perf scenario hovers and presses a button and a checkbox: `Frame::report` counts zero builds
  per hover and per press, and the scenario's allocation and byte counts are held by
  `flui_testing::perf::Baselines` with zero allocations per hover after the first.
- A test per family through `flui_testing::scenario::Tester`: a hover and a press repaint the
  control (its colours read back from `Tester::frame`) and build nothing.
- A test that a `Text` naming its own colour inside a button keeps it on hover, and one that a
  layout-affecting state style rebuilds exactly once per change.
- `flui-objects`: a `RenderPhysicalShape` whose live colour notifies is marked for paint and not
  for layout; a detached one is not marked.

## Pros and cons of the options

### 1. Rebuild on every state change

- Good, because it is what exists, and what Flutter does.
- Bad, because each hover rebuilds the control's subtree twice and each press twice more.

### 2. Live paint values

- Good, because it reuses the paint-only setters, the root colour `TextPainter::paint` already
  takes, and `RenderSubscription`.
- Bad, because each render object that reads a live value holds a subscription.

### 3. A colour filter over the label

- Good, because no text or icon render object changes.
- Bad, because a filter layer renders the label offscreen for every control on screen, and it
  recolours an image or a multicolour icon in the label as well.

### 4. Paint-phase signal reads

- Good, because it is the general form: any value any render object reads at paint, tracked
  without a typed carrier.
- Bad, because FLUI's signals are read only in `build` (ADR-0074), and tracking reads during
  `paint` changes the reactive graph's phases for every render object; a later record can make
  `LivePaint` a view of such a read without changing the controls.

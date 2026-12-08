# ADR-0423: A control's state colours are read at paint

- **Status:** Proposed
- **Date:** 2026-12-08
- **Related:** [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §3 (the
  states this record reads at paint, and its painter form, which this keeps),
  [ADR-0013](ADR-0013-render-object-attach-self-dirty-handle.md) (a render object's self-dirty
  handle), [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (a notifier
  commits, then calls)
- **Sources:** `flutter/flutter@3.50.1` (`ae9b586f34a8443573f82ef57c3bf914a908cbf7`),
  `androidx/compose` material3 (`Checkbox` and `CheckboxColors`, whose colours are read in
  `drawBehind`)

## Context and problem statement

ADR-0322 §3 makes a control's interaction states one `WidgetStatesController`, a `Listenable`
whose value a render object can read at paint. Only `InkWell`'s state layer does, through its
`Indication`, which resolves its colours when the states change and keeps them for its painter
(`packages/flui-material/src/ripple.rs`, `Indication::sync`). Every other catalog control
listens to its controller and rebuilds on each change, then resolves its style at build:

| Control | Rebuilt on a state change | Resolved at build |
|---|---|---|
| M3 buttons, `button_style_button.rs` | its whole composition: `ConstrainedBox`, `Material`, `InkWell`, `Padding`, `DefaultTextStyle` | `background_color`, `foreground_color` (folded into the label's `DefaultTextStyle`), `overlay_color`, `elevation`, `padding`, the three sizes, `shape`, `text_style` (`side` is not drawn yet) |
| `checkbox.rs`, `radio.rs`, `switch.rs` | the control and its `CustomPaint` painter | fill, check, thumb, track and outline colours; checkbox folds `Error` in, switch resolves both `Selected` ends |
| `floating_action_button.rs` | its composition | colours and elevation |
| `icon_button.rs` | the core | the icon colour, above the core that owns the controller |
| `input_decorator.rs` | the decoration, on hover | the decoration's colours |

One hover over a button rebuilds its composition on the way in and again on the way out, and a
press twice more. Flutter 3.50.1 does the same (`_ButtonStyleState` calls `setState` from its
states controller, `packages/flutter/lib/src/material/button_style_button.dart`). Compose's
material3 `Checkbox` reads its animated colours in `drawBehind`, so a toggle redraws without
recomposing.

What the code offers: `RenderPhysicalShape`'s colour, shadow colour and elevation setters are
paint-only and normalise the elevation (`crates/flui-objects/src/proxy/physical_model.rs`);
`TextPainter::paint` reads the root style's colour at paint and hands it to
`Canvas::draw_paragraph` (`crates/flui-painting/src/text_painter/paint.rs`), though the shaped
runs store span colours relative to that root (`parley_text/shape.rs`); a render object subscribes
a `Listenable` to its invalidation handle through `RenderSubscription`
(`crates/flui-objects/src/subscription.rs`); `flui_foundation::ValueListenable<T>` and
`ValueNotifier<T>` exist.

The question: where are a control's state-dependent colours resolved, what carries them to the
render objects that draw them (the surface, the label's text and icons), and when does a state
change still rebuild?

## Decision drivers

- A hover, a focus or a press of a catalog control builds nothing and allocates nothing; it
  repaints only the render objects whose painted value changed.
- No application code runs during paint: a style `Resolver` that panics is contained where it is
  today, at the control, not in the frame.
- A state that changes layout or semantics still reaches the build, and only that state.
- An application's `ButtonStyle` keeps its shape: a `WidgetStateProperty` per field.
- The label's colour is one channel: a span or an icon that names its colour keeps it, and one
  that does not follows the control.
- No offscreen layer per control.
- One form per need: the `CustomPaint` families keep ADR-0322 §3's painter form.

## Considered options

1. **Rebuild on every state change** (status quo, Flutter's shape).
2. **Resolve at paint**: each render object takes a property and the controller and resolves the
   property in `paint`.
3. **Resolve in the owner, paint reads a cell**: the control's state resolves its painted fields
   when its states, its view or its theme change, keeps them in `ValueNotifier`s it owns, and
   the render objects read those at paint.
4. **A colour filter over the label**: the control draws its label through a `srcIn` colour
   filter layer set to the resolved foreground.
5. **Paint-phase signal reads**: render objects read FLUI's signals in `paint`, tracked as
   Compose's snapshot system tracks draw-phase reads.

## Decision

Option 3.

1. **The owner resolves.** A control's state owns a `ControlColors` (one per family, a plain
   struct of `Rc<ValueNotifier<_>>` cells: background, foreground, elevation, and the family's
   own). It resolves every painted field against the control's effective states (the
   controller's value with what the control folds in itself, such as `Error`) in three places:
   the controller's listener, `did_update_view` and `did_change_dependencies`. A cell is set,
   and notifies, only when its value changed, so a hover that changes only the overlay repaints
   only the ink. A `Resolver` runs in the listener, whose panic the notifier's first-failure
   custody holds (ADR-0287), never in paint. Values are normalised where they are resolved: an
   elevation that is not finite or is negative becomes zero, as the setter does now. The cells
   live as long as the state, so their identity never changes and no inherited dependant
   rebuilds when a value does. The owner is also where a transition belongs: easing a cell
   towards its target over `ButtonStyle`'s animation duration is the owner's change, with no
   reader changed.
2. **The surface reads a cell.** `RenderPhysicalShape` takes `PaintValue<Color>` for its colour
   and shadow colour and `PaintValue<f64>` for its elevation:
   `enum PaintValue<T> { Fixed(T), Live(Rc<dyn ValueListenable<T>>) }` in `flui-painting`. A
   `Live` value is subscribed to the render object's invalidation handle on attach with
   `RenderSubscription` (impact `PAINT`) and closed on detach; `Fixed` behaves as today. A setter
   given the same `Rc` (pointer equality) does nothing.
3. **One foreground channel for the label.** `DefaultTextStyle` and `IconThemeData` carry the
   foreground as `PaintValue<Color>` in place of a bare colour: setting a fixed colour replaces
   a live one and the reverse. When the foreground is live, `Text` and `RichText` shape their
   paragraph with no root colour, so every span that names a colour keeps it explicitly, and
   `RenderParagraph` paints the spans that name none with the cell's value
   (`TextPainter::paint_with_root_color`); `Icon` with no colour of its own does the same and
   multiplies its opacity into the cell's value at paint. A `Text` or `Icon` that names its own
   colour ignores the channel. `ButtonStyleButton` stops folding the foreground into the text
   style and sets the channel on the `DefaultTextStyle` it mounts and on an `IconTheme` beside it.
4. **The `CustomPaint` families keep the painter form.** Checkbox, radio and switch painters read
   their family's cells at paint and return a listenable that merges them from `repaint`, as
   ADR-0322 §3 lets a painter return the controller. `IconButton` resolves its icon colour in
   the core's state, which owns the controller. `InputDecorator` resolves its decoration colours
   into cells on hover. No new carrier for them.
5. **What stays at build.** Padding, sizes, shape and the text style without its colour are
   resolved at build. The listener resolves them too and schedules a rebuild only when one
   resolves differently, or when `Disabled` changes (semantics and the node's switches read it,
   ADR-0322 §2). M3's defaults vary none of them by state.
6. **Order.** `ButtonStyleButton` first, then the FAB and `IconButton`, then checkbox, radio and
   switch, then the input decorator, each in its own change. `InkWell` still rebuilds once to
   attach its painter when an idle well shows a state and once to detach it at rest
   ([gaps](../gaps.md), ADR-0322 bullet); that remains the one build a hover costs until it is
   removed, and the gap bullet names the families left until the last one lands.

### Consequences

- Good, because a hover or a press repaints the render objects whose colour changed and builds
  nothing beyond `InkWell`'s attach, as Compose's checkbox does and Flutter's button does not.
- Good, because no application code runs during paint, and a panicking resolver is contained at
  its control as today.
- Good, because a span or icon that names its colour keeps it, by construction.
- Good, because colour transitions become an owner-side change.
- Bad, because `DefaultTextStyle` and `IconThemeData` change type for their colour, a breaking
  change to two public types.
- Bad, because every control family holds a few `ValueNotifier`s per instance.
- Neutral, because a state-dependent padding or size still rebuilds, as it must.

### Confirmation

- A perf scenario hovers and presses a button and a checkbox: `Frame::report` counts no build but
  `InkWell`'s attach and detach, and `flui_testing::perf::Baselines` holds the scenario's
  allocation and byte counts, with zero allocations per hover after the first.
- Per family, through `flui_testing::scenario::Tester`: a hover and a press repaint the control
  with its resolved colours and build nothing else; a style or theme change with no state change
  repaints with the new colours; an error checkbox paints its error fill.
- A `Text::rich` span naming the foreground's own colour keeps it while the button is pressed; a
  `Text` and an `Icon` naming their colour ignore the channel.
- A `Resolver` that panics on `Hovered` leaves the window presenting and is reported at its
  control.
- `flui-objects`: a `RenderPhysicalShape` whose live colour notifies is marked for paint and not
  layout; a detached one is not marked; a live elevation of `NaN` paints as zero.

## Pros and cons of the options

### 1. Rebuild on every state change

- Good, because it is what exists, and what Flutter does.
- Bad, because each hover rebuilds the control's composition twice and each press twice more.

### 2. Resolve at paint

- Good, because it needs no cells.
- Bad, because a `Resolver` runs in paint, where a panic discards the whole frame and is retried
  each frame; every reader repaints on every state bit, changed or not; and a style change with no
  state change notifies nothing.

### 3. Resolve in the owner, paint reads a cell

- Good, because it is the shape `Indication` already has, with one owner per resolved value and
  stable identity.
- Bad, because the owner must resolve in three places, and missing one leaves a stale colour; the
  per-family tests above hold each.

### 4. A colour filter over the label

- Good, because no text or icon render object changes.
- Bad, because a filter layer renders the label offscreen for every control on screen, and it
  recolours an image or a multicolour icon in the label.

### 5. Paint-phase signal reads

- Good, because it is the general form: any value any render object reads at paint, tracked
  without a typed carrier.
- Bad, because FLUI's signals are read only in `build` (ADR-0074), and tracking reads during
  `paint` changes the reactive graph's phases for every render object; a later record can make a
  cell a view of such a read without changing the readers.

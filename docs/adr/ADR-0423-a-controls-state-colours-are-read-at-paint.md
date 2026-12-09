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
   when its states, its view or its theme change, keeps them in cells it owns, and
   the render objects read those at paint.
4. **A colour filter over the label**: the control draws its label through a `srcIn` colour
   filter layer set to the resolved foreground.
5. **Paint-phase signal reads**: render objects read FLUI's signals in `paint`, tracked as
   Compose's snapshot system tracks draw-phase reads.

## Decision

Option 3.

1. **The cell.** `flui_foundation::NotifyingCell<T: Copy + PartialEq>` holds a `Cell<T>` and a
   `ChangeNotifier`: `get()` reads by value, `set(value)` commits and then notifies when the
   value changed (ADR-0287), and it is a `Listenable`. It is shared as `Rc<NotifyingCell<T>>`.
   `ValueNotifier` does not serve: its `set_value` takes `&mut self` and its `value` lends a
   reference, so no reader can hold it in an `Rc` beside the writer.
2. **The owner resolves, then commits.** A control's state owns a `ControlColors` (one per
   family: background, foreground, elevation and the family's own cells, such as a switch's
   colours at both `Selected` ends, which its painter interpolates by the thumb's position) and
   a mirror of what resolving reads: the view's style, the theme's and the default computed from
   the theme, set in `create_state` and replaced in `did_update_view`. The theme reaches the state
   through its view, which reads it in its own build. One function resolves every painted and
   layout field against the control's effective states (the controller's value with what the
   control folds in itself, such as `Error`) into locals; only when all fields resolved does the
   caller set the cells, each notifying only if it changed, and then fire the family's notifier
   (§5) once if any did. It runs in two places:
   - **The controller's listener**, on every change of the states. A `Resolver` that panics
     there changes no cell, and the listener schedules a rebuild whose `build` resolves again:
     the panic reaches the build and its `ErrorView` as it does today. The listener decides the
     rebuild (§6) before it sets the cells and schedules it before a cell reader's panic resumes.
   - **`build`**, which needs the layout fields. It resolves uncontained, so a resolver's panic
     reaches its `ErrorView`, and records the layout fields it composed with only when the cells
     took the whole resolution with no reader's panic; the listener's next change then rebuilds
     whatever it resolves, so the error view goes.

   No other hook resolves. The cells hold an unresolved value (no fill, no shadow) until the first
   build, which runs before the render objects that read them exist; `did_update_view` and
   `did_change_dependencies` are each followed by a build, and the states `did_update_view`
   writes reach the listener after the mirror is replaced. **Re-entry is a typed outcome.** A
   resolver or a cell reader that writes the controller runs its listener inside the resolve
   that is running: the owner marks a resolve and its commit as running (an RAII mark on the
   state's shared source), and a listener call that finds the mark returns `Busy` without
   resolving or setting a cell. The running resolve reads the controller again after each round
   and resolves again when the states moved, at most a fixed number of rounds
   (`RESOLVE_ROUNDS`, four). When the listener's rounds run out it sets no cell and schedules a
   rebuild, and when a cell reader moves the states during its commit it schedules one too.
   `build` composes its last resolution and schedules nothing: a rebuild asked during a build
   joins the same frame's drain, where a resolver that never settles would never let the frame
   end. No application code runs in paint.
3. **The surface reads a cell.** `RenderPhysicalShape` takes `PaintValue<Color>` for its colour
   and shadow colour and `PaintValue<f64>` for its elevation:
   `enum PaintValue<T> { Fixed(T), Live(Rc<NotifyingCell<T>>) }` in `flui-painting`. A `Live`
   value is subscribed to the render object's invalidation handle on attach with
   `RenderSubscription` (impact `PAINT`) and closed on detach or when the setter replaces it; a
   setter given the same `Rc` (pointer equality) does nothing. The elevation is normalised where
   it is read, so a live elevation that is not finite or is negative paints as zero whoever wrote
   it, and the owner normalises too.
4. **The label's foreground.** `TextStyle` keeps its serialisable `color`. `DefaultTextStyle`
   gains a live colour beside its style (`DefaultTextStyle::live_color(cell)`, which clears the
   style's own colour, so one of the two is set): `Text` and `RichText` whose merged style names
   no colour shape their paragraph with no root colour, so every span that names one keeps it,
   and `RenderParagraph` paints the others with the cell's value
   (`TextPainter::paint_with_root_color`). A `DefaultTextStyle` below that replaces the style
   replaces the live colour too, as it replaces the colour today; `AnimatedDefaultTextStyle`
   carries the live colour through its ticks unchanged and interpolates the rest.
   `IconThemeData`'s colour becomes `Option<PaintValue<Color>>`, and `IconTheme::merge` mounts a
   theme that keeps the ambient fields it does not set: the button merges its live foreground,
   so an application's icon size above it survives, and `IconButton` merges its size and symbol
   effect, so the live colour below it survives. `Icon` and `AnimatedIcon` read a live colour at
   paint, `Icon` multiplying its opacity into it there; both read no icon colour in `build`.
   `ButtonStyleButton` stops folding the foreground into the text style.
5. **The `CustomPaint` families keep the painter form.** Checkbox, radio and switch painters read
   their family's cells at paint and return the `ControlColors`' own notifier from `repaint`: one
   listenable per control, made once, as ADR-0322 §3 lets a painter return the controller.
   `IconButton` resolves its icon colour in the core's state, which owns the controller.
   `InputDecorator` resolves its decoration colours into cells on hover.
6. **What stays at build.** Padding, sizes, shape and the text style without its colour are read
   at build; until §4 lands for a family, its label's text style carries the foreground, so a
   foreground that varies by state rebuilds. `Disabled` is compared with them (semantics and the
   node's switches read it, ADR-0322 §2). The listener compares their resolved values with the
   last build's and schedules a rebuild when one differs, besides the rebuilds §2 schedules (a
   resolver's panic, rounds that ran out, states a cell reader moved). M3's defaults vary none of
   them by state.
7. **Order.** `ButtonStyleButton` first, then the FAB and `IconButton`, then checkbox, radio and
   switch, then the input decorator, each in its own change. `InkWell` still rebuilds once to
   attach its painter when an idle well shows a state and once to detach it at rest
   ([gaps](../gaps.md), ADR-0322 bullet); the gap bullet names it and the families left until
   the last one lands. A colour transition, when `ButtonStyle` gains its animation duration, eases
   the cells in the owner, with no reader changed.

### Consequences

- Good, because a hover or a press repaints the render objects whose colour changed and builds
  nothing beyond `InkWell`'s attach, as Compose's checkbox does and Flutter's button does not.
- Good, because no application code runs during paint, and a panicking resolver reaches the
  control's `ErrorView` as today.
- Good, because a span or icon that names its colour keeps it, by construction, and the
  button's icon theme no longer hides the ambient one's other fields.
- Bad, because `IconThemeData`'s colour changes type and `DefaultTextStyle` gains a second colour
  slot beside its style's, which its constructor keeps exclusive.
- Bad, because every control family holds a few cells and a mirror of its inputs per instance.
- Neutral, because a state-dependent padding or size still rebuilds, as it must.

### Confirmation

- The compiler: `PaintValue::Live` holds an `Rc<NotifyingCell<T>>`, which has no `&mut` setter
  and no reference getter; `IconThemeData`'s colour type change leaves no reader that takes a bare
  colour.
- A perf scenario hovers and presses a button and a checkbox: `Frame::report` counts no build but
  `InkWell`'s attach and detach, and `flui_testing::perf::Baselines` holds the scenario's
  allocation and byte counts; the hovers after the first allocate only what that attach and
  detach do.
- Per family, through `flui_testing::scenario::Tester`: a hover and a press repaint the control
  with its resolved colours and build nothing else; a style or theme change with no state change
  repaints with the new colours; an error checkbox paints its error fill; a switch's track and
  thumb colours follow its position; a state-dependent padding rebuilds once per change.
- A `Text::rich` span naming the foreground's own colour keeps it while the button is pressed; a
  `Text` and an `Icon` naming their colour ignore the live one; an `AnimatedIcon` in a button's
  label follows a hover; an `IconTheme` with size 18 above a `TextButton` sizes its label's icon.
- A `Resolver` that panics on `Hovered` changes no cell, and the control shows its `ErrorView`;
  a cell reader that panics in the listener's commit does not drop the rebuild a layout field
  asked for, and one that panics in the build's commit leaves no layout fields recorded, so the
  next change of the states rebuilds.
- Re-entry, per family's owner: a resolver that writes the states once commits the newest
  states' colours; a resolver that flips them at every call and a cell reader that flips them at
  every commit each end in one rebuild with the re-entered listener calls `Busy`, where a nested
  resolve would overflow the stack; a resolve that does not settle within its rounds sets no
  cell.
- `flui-objects`: a `RenderPhysicalShape` whose live colour notifies is marked for paint and not
  layout; a detached one holds no subscription, a setter called while it is detached subscribes
  nothing, and attaching it back subscribes each cell it holds once and is marked through it; a
  live elevation of `NaN` paints as zero; a `Live` value swapped for another resubscribes once.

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
- Bad, because the owner must resolve wherever an input changes, and missing one leaves a stale
  colour; the per-family tests above hold each.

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

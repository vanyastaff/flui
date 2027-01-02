# ADR-0423: A control's state colours are read at paint

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-08
- **Revised:** 2026-12-24: the colour a style paints its glyphs with is its `fill` (ADR-0509 §1);
  2026-12-29: §5 says where a painter's control reads the theme, §4 how a button's icon theme merges;
  2027-01-01: Confirmation names `crates/flui-foundation/tests/hosted.rs` directly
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
(`crates/flui-material/src/ripple.rs`, `Indication::sync`). Every other catalog control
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

What the code offers: `RenderPhysicalModel`'s colour, shadow colour and elevation setters are
paint-only and normalise the elevation (`crates/flui-objects/src/proxy/physical_model.rs`);
`TextPainter::paint` reads the root style's fill at paint and hands it to
`Canvas::draw_paragraph` (`crates/flui-painting/src/text_painter/paint.rs`), though the shaped
runs store span fills relative to that root (`parley_text/shape/shaper.rs`); a render object subscribes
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
3. **Resolve in the owner, paint reads its source**: the control's state resolves its painted
   fields when its states, its view or its theme change, keeps them in a source it owns, and the
   render objects read those at paint.
4. **A colour filter over the label**: the control draws its label through a `srcIn` colour
   filter layer set to the resolved foreground.
5. **Paint-phase signal reads**: render objects read FLUI's signals in `paint`, tracked as
   Compose's snapshot system tracks draw-phase reads.

## Decision

Option 3.

1. **One paint source per control.** A control family's painted fields are one `Copy` tuple
   record (`(Color, f64, Color, Color)` for the buttons: background, elevation, shadow and foreground), held in a `Cell` inside the
   one allocation the control's state shares with its controller's listener: a
   `flui_painting::PaintSource<R, O>`, which is `flui_foundation::Hosted<PaintRecord<R, O>>`, the
   record beside the family's owner data `O` and the listener list of that allocation.
   `SharedListenable::new` builds it with `Rc::new_cyclic` and keeps a weak reference to that allocation in
   it, which each `Subscription` holds and detaches through, so the list costs no allocation of
   its own, and the layout is `flui-foundation`'s: no code of the value runs to find the list, and
   a value moved out of its `Rc` admits no listener and drops the ones it holds at its next
   notify, and a debug build panics on either use. Moving it out is the only way a value leaves
   its allocation: the weak reference it keeps makes `Rc::get_mut` refuse. A `Pin<Rc<_>>` with
   `PhantomPinned` would refuse the move at compile time, but it takes `Rc::downgrade` from the
   readers that hold their source weakly and changes every signature that takes the source. The
   owner stores the record and then notifies when a field changed (ADR-0287), and the
   source is the `Listenable` its readers subscribe to: a commit that changes any field notifies
   once, the source holds one listener entry per render object that reads it, and a reader's
   subscription costs its relay. The buttons' owner data (`StyleTiers`) keeps the default
   style it computed inline too, so a button's painted state is that one allocation.
   `ValueNotifier` does not serve: its `set_value` takes `&mut self` and its `value` lends a
   reference, so no reader can hold it beside the writer. A cell with a `ChangeNotifier` of its
   own does not serve either: the notifier allocates its list apart the first time it is listened
   to, and a cell per field is a list and a subscription per field for what one record and one
   subscription carry.
2. **The owner resolves, then commits.** A control's state owns its painted record (one per
   family: background, foreground, elevation and the family's own fields, such as a switch's
   colours at both `Selected` ends, which its painter interpolates by the thumb's position) and
   a mirror of what resolving reads: the view's style, the theme's and the default computed from
   the theme, set in `create_state` and replaced in `did_update_view`. The theme reaches the state
   through its view, which reads it in its own build. One function resolves every painted and
   layout field against the control's effective states (the controller's value with what the
   control folds in itself, such as `Error`) into locals; only when all fields resolved does the
   caller store the record, which notifies once if a field changed. It runs in two places:
   - **The controller's listener**, on every change of the states. A `Resolver` that panics
     there changes no field, and the listener schedules a rebuild whose `build` resolves again:
     the panic reaches the build and its `ErrorView` as it does today. The listener decides the
     rebuild (§6) before it stores the record and schedules it before a reader's panic resumes.
   - **`build`**, which needs the layout fields. It resolves uncontained, so a resolver's panic
     reaches its `ErrorView`, and records the layout fields it composed with only when the record
     took the whole resolution with no reader's panic; the listener's next change then rebuilds
     whatever it resolves, so the error view goes.

   No other hook resolves. The record holds an unresolved value (no fill, no shadow) until the
   first build, which runs before the render objects that read it exist; `did_update_view` and
   `did_change_dependencies` are each followed by a build, and the states `did_update_view`
   writes reach the listener after the mirror is replaced. **Re-entry is a typed outcome.** A
   resolver or a reader of the record that writes the controller runs its listener inside the
   resolve that is running: the owner marks a resolve and its commit as running (an RAII mark on
   the state's shared source), and a listener call that finds the mark returns `Busy` without
   resolving or storing the record. The running resolve reads the controller again after each
   round and resolves again when the states moved, at most a fixed number of rounds
   (`RESOLVE_ROUNDS`, four). When the listener's rounds run out it stores nothing and schedules a
   rebuild, and when a reader moves the states during its commit it schedules one too. `build`
   reads the states again after its commit and resolves and commits again when they moved, at
   most `RESOLVE_ROUNDS` commits, so the record ends holding the colours of the states the
   controller holds; it schedules nothing, since a rebuild asked during a build joins the same
   frame's drain, where a resolver that never settles would never let the frame end. A write the
   controller takes while a control that writes it disposes (`InteractiveNode`'s whole teardown,
   a cancelled contact included, marked by `WidgetStatesController::is_disposing`) resolves
   nothing: the listener returns `Deferred` and schedules a rebuild, which runs only if the
   control still builds, so removing a control runs none of its resolvers. No application code
   runs in paint.
3. **The surface reads a field of the source.** `RenderPhysicalModel` takes `PaintValue<Color>`
   for its colour and shadow colour and `PaintValue<f64>` for its elevation, in `flui-painting`:
   `enum PaintValue<T> { Fixed(T), Live(LiveValue<T>) }`, where a `LiveValue<T>` holds the source
   as an `Rc` and the function that reads one field of it, made by
   `PaintValue::live(source, RecordField::<I>)` for the record's tuple field `I`. The reader is
   `flui-painting`'s own: `PaintField` is sealed and implemented for `RecordField<I>` of tuples of
   up to eight `Copy` fields, so the read at paint copies a field out of the record's `Cell` and no
   application code runs. A field is a type, not a closure, so a live value is two pointers and its
   construction allocates nothing, and one source paints any number of values of one type. The
   render object subscribes each distinct source of its live values once, compared by its `Rc`, to
   its invalidation handle on attach (impact `PAINT`): the subscription is held inline in the
   object and its relay, which holds a clone of the handle, is its one allocation. The relay has
   no gate of its own: a `PaintSource`'s withdrawal is `flui-foundation`'s and always takes the
   entry, and the handle's attachment epoch refuses its marks once the object detaches
   (ADR-0013). A subscription closes on detach or when a setter leaves no value reading its
   source; a setter given the same field of the same source does nothing. The elevation is
   normalised where it is read, so a live elevation that is not finite or is negative paints as
   zero whoever wrote it, and the owner normalises too.
4. **The label's foreground.** `TextStyle` keeps its `fill` as a value. `DefaultTextStyle`
   gains a live colour beside its style (`DefaultTextStyle::live_color(value)`, a
   `PaintValue<Color>` that reads the foreground from the control's source, which clears the
   style's own fill, so one of the two is set): a `Text` whose merged style names
   no fill shapes its paragraph with no root fill, so every span that names one keeps it,
   and `RenderParagraph` paints the others with the value read at paint
   (`TextPainter::paint_with_root_color`). A `DefaultTextStyle` below that replaces the style
   replaces the live colour too, as it replaces the colour today; `AnimatedDefaultTextStyle`
   carries the live colour through its ticks unchanged and interpolates the rest.
   `IconThemeData`'s colour becomes `Option<PaintValue<Color>>`, and `IconThemeData::merge` keeps the
   ambient fields the other theme does not set: the button mounts one icon theme, the ambient one
   with its live foreground and what its family adds (`IconButton`'s size and symbol effect), so an
   application's icon size above a button reaches the icon in it. The merge is of data and not a
   widget, which would cost each button an element more. `Icon` and `AnimatedIcon` read a live
   colour at paint, `Icon` multiplying the theme's opacity into it there; both read no icon colour
   in `build`. `ButtonStyleButton` stops folding the foreground into the text style.
5. **The `CustomPaint` families keep the painter form.** Checkbox, radio and switch painters read
   their family's record at paint and return the control's source from `repaint`: one
   listenable per control, made once, as ADR-0322 §3 lets a painter return the controller.
   A control that paints this way reads the theme in its own state's build and adds no element for
   it; the states its `did_update_view` writes resolve in the build that follows.
   `IconButton` leaves its icon colour to the core, whose foreground it is.
   `InputDecorator` resolves its fill, its underline and the colour of its label into its record on
   hover; the label reads its colour through a `DefaultTextStyle::merge` of its style over the
   text style around the field.
6. **What stays at build.** Padding, sizes, shape and the text style without its colour are read
   at build. `Disabled` is compared with them (semantics and the
   node's switches read it, ADR-0322 §2). The listener compares their resolved values with the
   last build's and schedules a rebuild when one differs, besides the rebuilds §2 schedules (a
   resolver's panic, rounds that ran out, states a reader moved). M3's defaults vary none of
   them by state.
7. **Order.** `ButtonStyleButton` first, then the FAB and `IconButton`, then checkbox, radio and
   switch, then the input decorator, each in its own change. `InkWell` still rebuilds once to
   attach its painter when an idle well shows a state and once to detach it at rest
   ([gaps](../gaps.md), ADR-0322 bullet).
   A colour transition, when `ButtonStyle` gains its animation duration, eases
   the record in the owner, with no reader changed.

### Consequences

- Good, because a hover or a press repaints the render objects whose colour changed and builds
  nothing beyond `InkWell`'s attach, as Compose's checkbox does and Flutter's button does not.
- Good, because no application code runs during paint, and a panicking resolver reaches the
  control's `ErrorView` as today.
- Good, because a span or icon that names its colour keeps it, by construction, and the
  button's icon theme no longer hides the ambient one's other fields.
- Bad, because `IconThemeData`'s colour changes type and `DefaultTextStyle` gains a second colour
  slot beside its style's, which its constructor keeps exclusive.
- Bad, because every control family holds its painted record, a mirror of its inputs and the
  fields of its last build per instance, in the one allocation its state shares with its
  listener, and each render object that reads it one subscription, whose relay is an allocation:
  a button costs that relay and the source's bytes beyond a button that rebuilds, whose default
  style the source holds inline in place of an allocation of its own.
- Neutral, because a state-dependent padding or size still rebuilds, as it must.

### Confirmation

- The compiler: `PaintValue::Live` reads a field through `PaintField`, sealed in
  `flui-painting` (`paint_field_is_sealed` in `tests/compile_fail/`), so the read at paint copies
  a field of the record and runs no application code; a `SharedListenable` is built only by `SharedListenable::new`,
  so no value can hand its subscriptions a list other than its own; `IconThemeData`'s colour type
  change leaves no reader that takes a bare colour.
- A perf scenario hovers and presses a button and a checkbox: `Frame::report` counts no build but
  `InkWell`'s attach and detach, and `flui_testing::perf::Baselines` holds the scenario's
  allocation and byte counts. A button's painted state is one allocation, the source its state
  already shares, and its surface one subscription; after the first hover, a hover and a press
  allocate nothing on the owner's path from the controller, through its listener, to a mounted
  surface's relay (`a_hover_and_press_after_the_first_allocate_nothing`, counted per thread by
  `CountingAllocator` around each state change), since a pointer step through the scenario tester
  also counts the frame's own input routing, paint and scene.
- Per family, through `flui_testing::scenario::Tester`: a hover and a press repaint the control
  with its resolved colours and build nothing else; a style or theme change with no state change
  repaints with the new colours; an error checkbox paints its error fill; a switch's track and
  thumb colours follow its position; a state-dependent padding rebuilds once per change.
- A `Text::rich` span naming the foreground's own colour keeps it while the button is pressed; a
  `Text` and an `Icon` naming their colour ignore the live one; an `AnimatedIcon` in a button's
  label follows a hover; an `IconTheme` with size 18 above a `TextButton` sizes its label's icon.
- A `Resolver` that panics on `Hovered` changes no field, and the control shows its `ErrorView`;
  a reader of the record that panics in the listener's commit does not drop the rebuild a layout
  field asked for, and one that panics in the build's commit leaves no layout fields recorded, so
  the next change of the states rebuilds.
- Re-entry, per family's owner: a resolver that writes the states once commits the newest
  states' colours, and so does a reader that writes them once during the build's commit; a
  resolver that flips them at every call and a reader that flips them at every commit each end in
  one rebuild with the re-entered listener calls `Busy`, where a nested resolve would overflow
  the stack; a resolve that does not settle within its rounds stores nothing; a control removed
  while pressed runs none of its resolvers as it goes.
- `flui-foundation`: a `SharedListenable` value moved out of its `Rc` admits no listener, releases the
  ones it holds at its next notify and panics in a debug build; a nested round after a contained
  panic returns to its caller (`crates/flui-foundation/tests/hosted.rs`).
- `flui-objects`: a `RenderPhysicalModel` whose live colour notifies is marked for paint and not
  layout; values that read one source subscribe it once, and the subscription goes when no value
  reads it; a detached one holds no subscription, a setter called while it is detached subscribes
  nothing, and attaching it back subscribes each source it holds once and is marked through it; a
  live elevation of `NaN` paints as zero; a `Live` value swapped for another source resubscribes
  once; a source whose `listen` panicked is subscribed by the next setter that reads it.

## Pros and cons of the options

### 1. Rebuild on every state change

- Good, because it is what exists, and what Flutter does.
- Bad, because each hover rebuilds the control's composition twice and each press twice more.

### 2. Resolve at paint

- Good, because it needs no source per control.
- Bad, because a `Resolver` runs in paint, where a panic leaves its control out of the frame until
  the control is marked again (ADR-0478); every reader repaints on every state bit, changed or not;
  and a style change with no state change notifies nothing.

### 3. Resolve in the owner, paint reads its source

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
  source a view of such a read without changing the readers.

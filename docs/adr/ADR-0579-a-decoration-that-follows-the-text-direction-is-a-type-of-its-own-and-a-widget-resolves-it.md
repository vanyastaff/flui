# ADR-0579: A decoration that follows the text direction is a type of its own, and a widget resolves it

- **Status:** Proposed (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0027](ADR-0027-owner-affine-ui-realms.md)
  (a behaviour crosses over, a shape does not),
  [ADR-0423](ADR-0423-a-controls-state-colours-are-read-at-paint.md)
  (the fill and border a control changes at paint)
- **Sources:** `flutter/flutter@3.50.4`, files under `packages/flutter/lib/src/`

## Context and problem statement

An application in Arabic or Hebrew is laid out from right to left. A fade that starts under the
title, a badge rounded on its outer side, a rule along the start edge and a picture held to the end
of a card have to turn with it. `Align`, `Container` and `Stack` take an `AlignmentDirectional` and
turn by themselves. A `BoxDecoration` does not: `LinearGradient::begin`, `RadialGradient::center`,
`SweepGradient::center` and `DecorationImage::alignment` are `Alignment`, its border is a `Border` and
its corners a `BorderRadius`. `BorderDirectional` and `BorderRadiusDirectional` exist, and no widget
takes them. An author reads `Directionality` in `build` and resolves each part by hand, and one who
forgets ships a gradient that runs the wrong way: nothing fails.

Where does a directional part of a decoration live, and who gives it the direction?

## Decision drivers

- The author writes the direction once, in the part that has it, and reads no `Directionality`.
- A painter cannot be handed a part nobody resolved.
- A decoration with no directional part takes no dependency on `Directionality`, and costs what it
  costs now in size and in time.
- Two decorations blend without a third kind of value between a physical and a directional part.
- One rule for the border, the corners, the gradient and the image.

## Considered options

1. A directional decoration is a type of its own, which a widget resolves into a `BoxDecoration` when
   it configures its render object.
2. The parts of `BoxDecoration` become the `…Geometry` types, and painting takes a `TextDirection`,
   as in Flutter.
3. `BoxDecoration` keeps its types, and a helper resolves the parts in `build`.
4. The gradient is mirrored about the middle of the box when the direction is right to left.

## Decision

Chosen option: 1, because it is the only one in which the compiler refuses an unresolved part at the
painter, and it leaves every physical decoration as it is.

**§1 The types.** `flui-painting` gains `BoxDecorationDirectional`. It has the parts of a
`BoxDecoration`, and each part that has a side is one that may follow the text:

| Part | Type |
|---|---|
| border | `BorderGeometry` (`Border` or `BorderDirectional`) |
| corners | `BorderRadiusGeometry` (`BorderRadius` or `BorderRadiusDirectional`) |
| gradient | `GradientGeometry` (`Gradient` or `Gradient<AlignmentDirectional>`) |
| image | `DecorationImage<AlignmentGeometry>` |
| colour, shadows, shape | as in `BoxDecoration` |

`Gradient`, `LinearGradient`, `RadialGradient`, `SweepGradient` and `DecorationImage` take the type of
their anchors as a parameter whose default is `Alignment`:

```rust
pub struct LinearGradient<A = Alignment> { pub begin: A, pub end: A, /* … */ }
```

The constructor takes the type from its arguments, and `LinearGradient::along_text(ramp)` runs from
the start to the end of a line. A shadow keeps its offset: light does not turn with the text. The
angles of a `SweepGradient` keep their sense, as in Flutter; only its centre moves.

**§2 Resolving.** `BoxDecorationDirectional::resolve(&self, TextDirection) -> BoxDecoration` is the one
way to a painter. `BoxDecoration::paint`, `hit_test`, `ink_bounds` and `lerp`, the render objects and
the engine see physical parts alone and take no direction.

**§3 The widgets.** `DecoratedBox::new`, `DecoratedSliver::new`, `Container::decoration` and
`TableRow::decoration` take `impl Into<DecorationGeometry>`, an enum of the two decorations, in the
shape of `AlignmentGeometry`. The view resolves a directional one through `Directionality` when it
configures its render object, and only then takes the dependency, so a change of direction
reconfigures the box and builds nothing above it. The author writes:

```rust
DecoratedBox::new(
    BoxDecorationDirectional::new()
        .gradient(LinearGradient::along_text([BLUE, CLEAR]))
        .border(BorderDirectional::new(Some(rule), None, None, None)),
)
```

**§4 Blending.** An implicitly animated widget resolves both ends in the direction it has now and
blends two `BoxDecoration`s. A change of direction during the animation starts from what is shown.
`BoxDecorationDirectional` has no `lerp`.

**§5 Not part of it.** A gradient that fills text (`TextStyle::with_gradient`) stays physical: a
paragraph has a direction of its own, which may differ from the ambient one. An image that is itself
turned over in right-to-left text (`matchTextDirection` in Flutter) is a property of the image and not
of its place. Each is a decision of its own.

### Consequences

- Good: a decoration that reaches a painter has a direction already; the wrong call does not compile.
- Good: code that writes a `BoxDecoration` today compiles unchanged, except where a type that had no
  parameter is named in a position that infers none.
- Good: `BorderDirectional` and `BorderRadiusDirectional` get a widget that takes them.
- Bad: a decoration has a second type with the same parts. A part added to one is added to the other,
  which an exhaustive destructuring in `resolve` makes a compile error to forget.
- Bad: a theme that stores a `BoxDecoration` (`DataTableThemeData`) has to widen its field before a theme
  can carry a directional one.

### Confirmation

- A `compile_fail` doctest: `BoxDecorationDirectional` has no `paint`, and a `LinearGradient` of
  `AlignmentDirectional` is not a `Gradient`.
- Widget tests through the public API: for each of the four parts, the drawing in right-to-left text
  is the mirror of the one in left-to-right text; a change of `Directionality` repaints it with no build
  of the parent; a `DecoratedBox` of a `BoxDecoration` does not hear of the change.
- A test that `size_of::<BoxDecoration>()` is what it was.

## Pros and cons of the options

### 1. A type of its own

- Good: the state "directional and not resolved" is visible in the type, and ends at the widget.
- Good: a blend has two physical ends, so there is no part that is half of each kind.
- Bad: one more name for the author to know, and a parameter on five types.

### 2. Geometry parts and a direction at paint

Flutter's shape: `Gradient.createShader` takes a nullable `TextDirection` (`painting/gradient.dart:225`),
and `BoxDecoration.hitTest`, the border, the corners and the image each take it too
(`painting/box_decoration.dart:375`, `:583`; `painting/decoration_image.dart:426`).

- Good: one decoration type.
- Bad: the direction is nullable at every step, and a missing one is found when the box is painted.
- Bad: every render object with a decoration carries a direction, and so does each custom painter that
  paints one, where most have nothing directional.
- Bad: a blend of an `Alignment` and an `AlignmentDirectional` needs a value that is neither
  (`_MixedAlignment`, `painting/alignment.dart:676`).

### 3. A helper in `build`

- Good: no new type.
- Bad: what exists now, with a shorter name. Forgetting it still compiles and still looks right to an
  author who reads left to right.

### 4. Mirroring the drawing

- Good: one flag on the box.
- Bad: it turns over the picture in the box as well as its place, and a gradient that is physical on
  purpose, such as light from the left.
- Bad: it says nothing for one part apart from another.

# ADR-0579: A decoration names the frame its sides are in, and a widget resolves the one that follows the text

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-29
- **Related:** [ADR-0027](ADR-0027-owner-affine-ui-realms.md)
  (types take the place of checks another framework makes at run time),
  [ADR-0423](ADR-0423-a-controls-state-colours-are-read-at-paint.md)
  (the fill and border a control changes at paint)
- **Sources:** `flutter/flutter@3.50.4`, files under `packages/flutter/lib/src/`;
  [CSS Logical Properties and Values Level 1](https://www.w3.org/TR/css-logical-1/);
  [euclid](https://docs.rs/euclid/latest/euclid/), whose lengths and points carry their space as a type
  parameter

## Context and problem statement

An application in Arabic or Hebrew is laid out from right to left. A fade that starts under the
title, a badge rounded on its outer side, a rule along the start edge and a picture held to the end
of a card have to turn with it. `Align` and `Stack` take an `AlignmentDirectional` and turn by
themselves. A `BoxDecoration` does not: `LinearGradient::begin`, `RadialGradient::center`,
`SweepGradient::center` and `DecorationImage::alignment` are `Alignment`, its border is a `Border` and
its corners a `BorderRadius`. `BorderDirectional` and `BorderRadiusDirectional` exist, and no widget
takes them. An author reads `Directionality` in `build` and resolves each part by hand, and one who
forgets ships a gradient that runs the wrong way: nothing fails.

Where does a directional part of a decoration live, and who gives it the direction?

## Decision drivers

- In a box, a sliver, a container and a table row the author writes the direction once, in the part
  that has it, and reads no `Directionality`.
- A painter cannot be handed a part nobody resolved.
- A decoration with no directional part costs its render object what it costs now.
- Two decorations blend without a third kind of value between a physical and a directional part.
- One rule for the border, the corners, the gradient and the image, and one list of parts.

## Considered options

1. `BoxDecoration` takes the frame of its sides as a type parameter, and a widget resolves the one
   that follows the text into the physical one when it configures its render object.
2. The same, with the directional decoration as a second type with the same parts.
3. The parts of `BoxDecoration` become the `…Geometry` types, and painting takes a `TextDirection`,
   as in Flutter.
4. `BoxDecoration` keeps its types, and a helper resolves the parts in `build`.
5. The drawing is mirrored about the middle of the box when the direction is right to left.

## Decision

Chosen option: 1, because the compiler refuses an unresolved part at the painter, as in option 2, and
the parts are listed once.

**§1 The frame.** `BoxDecoration<T = f64, S = Physical>`, where `S: Sides` is a sealed trait that names
the type of each part that has a side:

| Part | `Physical` | `Logical` |
|---|---|---|
| border | `Border` | `BorderGeometry` (`Border` or `BorderDirectional`) |
| corners | `BorderRadius` | `BorderRadiusGeometry` (`BorderRadius` or `BorderRadiusDirectional`) |
| anchors of the gradient, the border's gradient and the image | `Alignment` | `AlignmentGeometry` (exists) |

`Logical` is the word of CSS for the frame of start and end. Its parts may still be physical, so one
decoration can hold a rule along the start edge and a light that comes from the left.
`BoxDecoration::new()` makes a physical one and `BoxDecoration::directional()` a logical one. The
setters of the logical one take `impl Into` of its parts.

**§2 The anchors.** `Gradient`, `LinearGradient`, `RadialGradient`, `SweepGradient` and
`DecorationImage` take the type of their anchors as a parameter `A: Copy = Alignment`:

```rust
pub struct LinearGradient<A: Copy = Alignment> { pub begin: A, pub end: A, /* … */ }
```

`LinearGradient::new` takes it from its arguments, and `LinearGradient::along_text(ramp)` runs from the
start to the end of a line. A gradient of `Alignment` or of `AlignmentDirectional` converts into one of
`AlignmentGeometry`, which also holds one anchor of each. `DecorationImage::new` makes an image of
`Alignment`, and `with_alignment<B: Copy>(self, B) -> DecorationImage<B>` changes the type. The angles of
a `SweepGradient` keep their sense, as in Flutter; only its centre moves.

**§3 Resolving.** `BoxDecoration<T, Logical>::resolve(&self, TextDirection) -> BoxDecoration<T>` is the one
way to a painter. `paint`, `hit_test`, `ink_bounds` and `lerp` exist on the physical one alone; the render
objects and the engine take no direction.

**§4 The widgets.** What takes a decoration is one of two kinds:

| Taker | Takes | Why |
|---|---|---|
| `DecoratedBox::new`, `DecoratedSliver::new`, `Container::decoration`, `TableRow::decoration` | `impl Into<DecorationGeometry>`, an enum of the two frames | an author writes it in place |
| `DataTable::decoration` and its theme field, `MenuStyle::surface` | the same | they hand it to one of the above |
| `DecoratedBoxTransition` | physical | it plays an `Animation<BoxDecoration>`, whose ends are blended (§5) |
| `DecoratedBox::fill_and_border` | physical | a control resolves the record it writes, and with it the border of its states (ADR-0423) |
| `RawMagnifier` | physical | its outline has no start |

The view resolves a logical decoration through `Directionality` when it configures its render object,
and only then takes the dependency, so a change of direction reconfigures the box and builds nothing
above it. (`Table` depends on it already, for the order of its columns.) A border given by
`fill_and_border` takes the place of the decoration's in either frame, as it does now.

```rust
DecoratedBox::new(
    BoxDecoration::directional()
        .gradient(LinearGradient::along_text([BLUE, CLEAR]))
        .border(BorderDirectional::new(Some(rule), None, None, None)),
)
```

**§5 Blending.** Two physical decorations blend. Who animates a logical one resolves both ends first, in
`build`; `BoxDecoration<T, Logical>` has no `lerp`.

**§6 Not part of it.** Each of these is a decision of its own:

- A shadow keeps a physical offset. One that follows the text, as the shadow at the edge of a page in
  transition does, is resolved by who makes it, as it is now.
- A gradient that fills text (`TextStyle::with_gradient`): a paragraph has a direction of its own, which
  may differ from the ambient one.
- `Image::alignment` and `Container::alignment`, which are physical and hold no decoration: they take
  an `AlignmentGeometry` by the rule `Align` already follows.
- An image that is itself turned over in right-to-left text (`matchTextDirection` in Flutter): a property
  of the image, not of its place.

### Consequences

- Good: a decoration that reaches a painter has a direction already; the wrong call does not compile.
- Good: `BorderDirectional` and `BorderRadiusDirectional` get widgets that take them.
- Good: a part added to the decoration is added once.
- Neutral: code that writes a `BoxDecoration` compiles unchanged, except where a setter that becomes
  generic is handed a value that takes its type from the parameter (`.into()`, `Default::default()`).
- Bad: a second parameter on `BoxDecoration`, and associated types in the bounds of what is derived for
  it (`Clone`, `PartialEq`, `serde`).
- Bad: a view stores the enum of the two frames, one tag larger than the decoration. `Container` shares
  one allocation between the view and its render object; a logical decoration there is resolved into a
  new one at each configuration, with its own box for a gradient and an image and its own list of shadows.

### Confirmation

- Trybuild cases: a logical decoration has no `paint` and no `lerp`, and a physical `BoxDecoration`
  takes no gradient of `AlignmentDirectional`.
- Widget tests through the public API: for each of the four parts, the drawing in right-to-left text
  is the mirror of the one in left-to-right text; a change of `Directionality` repaints it with no build
  of the parent; a `DecoratedBox` of a physical decoration does not hear of the change.
- A test that `size_of::<BoxDecoration>()` is what it was.
- The derives and the serialized form of a physical decoration are those of today: a stored one reads
  back.

## Pros and cons of the options

### 1. The frame as a parameter

As euclid keeps lengths of two spaces apart by a type parameter, with one implementation.

- Good: "directional and not resolved" is visible in the type, and ends at the widget.
- Good: a blend has two physical ends, so there is no part that is half of each kind.
- Bad: the signatures of `BoxDecoration` name the parts through a trait.

### 2. A second type

- Good: no trait and no associated type; each struct reads plainly.
- Bad: two lists of the same parts, two sets of setters and two serialized forms to keep alike.

### 3. Geometry parts and a direction at paint

Flutter's shape: `Gradient.createShader` takes a nullable `TextDirection` (`painting/gradient.dart:225`),
and `BoxDecoration.hitTest`, the border, the corners and the image each take it too
(`painting/box_decoration.dart:375`, `:583`; `painting/decoration_image.dart:426`).

- Good: one decoration type with no parameter.
- Bad: the direction is nullable at every step, and a missing one is found when the box is painted.
- Bad: every render object with a decoration carries a direction, and so does each custom painter that
  paints one, where most have nothing directional.
- Bad: a blend of an `Alignment` and an `AlignmentDirectional` needs a value that is neither
  (`_MixedAlignment`, `painting/alignment.dart:676`).

### 4. A helper in `build`

- Good: no new type.
- Bad: what exists now, with a shorter name. Forgetting it still compiles and still looks right to an
  author who reads left to right.

### 5. Mirroring the drawing

- Good: one flag on the box.
- Bad: it turns over the picture in the box as well as its place, and a gradient that is physical on
  purpose, such as light from the left.
- Bad: it says nothing for one part apart from another.

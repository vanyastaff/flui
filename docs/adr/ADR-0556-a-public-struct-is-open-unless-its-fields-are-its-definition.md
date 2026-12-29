# ADR-0556: A public struct is open unless its fields are its definition

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-25
- **Related:** [ADR-0329](ADR-0329-a-public-enum-is-open-unless-its-closure-is-a-decision.md) (the
  same question for enums); [ADR-0325](ADR-0325-a-context-is-bound-as-ctx-and-a-description-builder-has-no-with.md)
  §2 (how a builder method is named);
  [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) (what the Stable promise covers);
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (the ladder)

## Context and problem statement

A struct whose fields are all public can be built by a literal and taken apart by a pattern in any
crate. A field added to it breaks both, and `#[non_exhaustive]` added later breaks them as well. So
the first publication fixes, for each such struct, whether it can grow. ADR-0329 made that a
decision for enums; for structs nothing does. `flui-painting`, `flui-layer` and `flui-rendering`
export 115 of them without the attribute, and `flui-engine` three in its test kit. Some are pairs of
coordinates. Others have grown with the features they carry: `TextSpan` holds a link, `BoxShadow`
an inset flag, `ScenePublication` a cadence. How is it decided, before the first publication and
after it, which of them can grow?

## Decision drivers

- A field added in a minor release breaks no application.
- An application reads any field and sets any it may choose; to describe a shadow or a span it
  names only the fields it cares about.
- A value on the frame path costs what it cost: no box, no builder type, no branch.
- The rule stands on the first rung that can state it (ADR-0303) and holds on every target and
  under every feature the crate builds for.

## Considered options

1. `clippy::exhaustive_structs`: a struct with only public fields is `#[non_exhaustive]`, or
   carries `#[expect(clippy::exhaustive_structs, reason = "…")]` that says why its fields cannot
   change.
2. Private fields with getters and a builder type.
3. Structs stay closed, and a new field waits for a major release.
4. Default field values ([RFC 3681](https://rust-lang.github.io/rfcs/3681-default-field-values.html))
   on a closed struct, so that an application writes `BoxShadow { color, .. }`.

## Decision

Chosen option: 1, because it is the tool enums already have, and `#[non_exhaustive]` takes from an
application only the literal: every field stays public to read and to assign.

```rust
#[non_exhaustive]                         // a constructor, then what differs
pub struct BoxShadow { pub color: Color, pub offset: Offset<f64>, /* … */ }
let shadow = BoxShadow::new(Color::BLACK, Offset::new(0.0, 2.0), 4.0, 0.0).with_inset(true);

#[non_exhaustive]                         // the framework builds it
pub struct LineMetrics { pub ascent: f64, /* … */ }

#[expect(clippy::exhaustive_structs, reason = "a point of a box has two coordinates")]
pub struct Alignment { pub x: f64, pub y: f64 }
```

### 1. The rule

A struct is closed for one of three reasons, written in its `reason`:

- **something outside FLUI fixes its fields**: geometry (the coordinates of a point, the least and
  the greatest size of a box, its four sides), a colour space, a font format, a standard, an
  operating system's interface;
- **it has no field, and its name says all there is**: a marker of a phase or a protocol, a
  strategy with nothing to choose, an error that states one fact;
- **every consumer must handle a new field**: a new one is meant to break each pattern that takes
  the struct apart, because one that skipped it would be wrong.

Every other struct is open. Where the reasons may seem to pull both ways:

| Struct | | Why |
|---|---|---|
| `BoxConstraints` | closed | two axes, a least and a greatest size on each |
| `SliverConstraints` | open | what a viewport tells a sliver is FLUI's choice |
| `BoxParentData`, `StackParentData` and the other parent data | open | a parent may come to keep more of a child |
| `ColorStop` | closed | CSS: a colour at a place |
| `TextPosition` | closed | an offset has two sides where two directions or two lines meet |
| `Vertex3d` | closed | the engine takes it apart into the vertex it uploads, and has to upload a new attribute |
| `Synthesis`, `PlacedGlyph`, `SurfaceKey` | open | a key may come to hold more |
| `RegisterFontError` | open | it may come to say what was wrong with the font |

### 2. Building an open struct

- One that an application writes has a constructor that takes what has no default, or `Default`,
  and a builder method for what it often sets beside that: `with_x` on a value such as a style or a
  shadow, the bare name on the types ADR-0325 §2 calls descriptions (`ParagraphSpec`). Any field may
  also be assigned.
- One that the framework reports has a public constructor only where another crate builds it.
- A constructor does not change when a field is added. The field gets the value that keeps the old
  meaning, and its builder method.
- An open struct without fields cannot be named as a value in another crate: an error returned
  elsewhere has a constructor, and a test compares with `matches!`.

### 3. Where the rule holds

The crate attribute `#![warn(clippy::exhaustive_structs)]` turns it on, and CI's `-D warnings`
makes it an error. `flui-painting`, `flui-layer`, `flui-rendering` and `flui-engine` carry it.
`docs/gaps.md` lists the published crates that do not yet; when the last one does, the line moves to
`[workspace.lints.clippy]`, as the one for enums did (ADR-0329 §1). The attribute turns the lint
on where a crate is decided. An `expect` at the root of the others would fail on a target or
under a feature where the crate exports no such struct, and would accept each new one.

### Consequences

- Good: whether a struct can grow is on its declaration, and a closed one says why.
- Good: a field can be added to a style, a paint or a report without a major release.
- Bad: another crate (the crate's own `tests/`, its benches and doctests are other crates) writes
  no literal of an open struct and no `..Default::default()`, and a pattern over one ends in `..`,
  so it does not notice a new field.
- Neutral: the attribute changes nothing in the compiled code. Inside its crate a struct is built
  and matched as before.

### Confirmation

clippy holds that each struct is open or carries a reason. The reason, and §2, are read in the
review of the pull request that adds the struct.

## Pros and cons of the options

### 1. The lint, with a reason at each closed struct

- Good: the pinned toolchain states the rule; no list of names.
- Good: a point keeps its literal and its pattern, where they read best.
- Bad: each reason is prose a reviewer judges.

### 2. Private fields

- Good: a field can also be renamed or stored in another form.
- Bad: two methods for each field, and an application matches none of them. The types whose fields
  depend on each other are private already; in these any value of one field goes with any of the
  others.

### 3. Closed

- Good: literals everywhere.
- Bad: each property that CSS or a platform adds to a shadow, a text style or a decoration is a
  major release for every application, one that never uses it included.

### 4. Default field values

- Good: a literal that names what differs, checked at compile time, with room to grow: what
  Flutter's named parameters give.
- Bad: [unstable](https://doc.rust-lang.org/nightly/unstable-book/language-features/default-field-values.html).
  The compiler refuses it together with `#[non_exhaustive]`, so a struct has one or the other.
  Going from option 1 to it later removes the attribute and adds the defaults, and breaks no
  application.

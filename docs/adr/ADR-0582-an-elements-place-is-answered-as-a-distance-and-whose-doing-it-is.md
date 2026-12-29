# ADR-0582: An element's place is answered as a distance and whose doing it is, measured on what is drawn

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  §5 (a check of layout has one evaluator, over facts of the frame);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) §1 (the group
  `layout`, reserved there, joins the table here);
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §9 (which
  tools a model is shown);
  [ADR-0486](ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md) §1
  (an answer a model reads is lines);
  [ADR-0242](ADR-0242-typed-inspect-and-tracing-conventions.md) (how a render object describes its
  configuration)
- **Sources:** cited inline by address, read on 2026-12-29

## Context and problem statement

A program that changes a screen has to learn whether the label it moved is centred now, and which
line to change where it is not. What it has are a picture and trees of boxes. A picture is a poor
instrument for a small distance: vision models answer 58% of the questions of a benchmark of simple
geometry, and fail most where shapes are close (<https://arxiv.org/abs/2407.06581>). A tree of boxes
(`inspect.render_tree`) holds the numbers, some hundred bytes for each render object, and leaves the
reader to pick the right two, to subtract them, and to guess which wrapper between them did it.

Other tools stop at one of the two. The Chrome DevTools protocol gives the margin, border, padding
and content boxes of one node (`DOM.getBoxModel`); Playwright's MCP server adds a box to each line
of its snapshot (<https://playwright.dev/mcp/snapshots>); Flutter's inspector draws padding,
alignment and baselines for a person to look at
(<https://docs.flutter.dev/tools/devtools/inspector>); Compose asserts one node's bounds.

Scope: one read of the protocol, what it measures and what it answers. The rule and the expectations
over the same facts (`off_centre` of ADR-0238 §10, `Tester::expect_centred`, `Tester::expect_even_gaps`),
and the reason for a size, are not decided here. A whole layout kept and compared is
[ADR-0589](ADR-0589-a-layout-is-kept-as-the-boxes-of-its-elements-and-what-moved-is-said-in-changes-that-are-alike.md).

What does a reader ask of a frame's layout, and what does it get?

## Decision drivers

- The answer names what to change: a number without its cause sends the reader to search the source.
- The reader pays for every byte, on every later turn (ADR-0486).
- A frame nobody asks about pays nothing: no record is kept in layout or paint.
- A render object an application writes is explained as the framework's own are, with nothing to
  implement.
- What is measured agrees with what is seen.

## Considered options

1. Every element's facts as a list: box, clip, padding, alignment, baselines.
2. The distance between two things, and the share each render object has in it (chosen).
3. Expectations alone: a caller states what should hold and hears whether it does.

## Decision

Chosen: 2. It is the question itself, and what 3 will evaluate.

### §1. One method answers one element

`layout.explain {element, to?}` is a row of the group `layout` (an examination), read-only, tier
`layout`. It answers a `LayoutReading`: the element's drawn box; `placed`, how its content stands to
the box drawn around it, or, with `to`, how the element stands to that other one; `row` and
`column`, the gaps between it and its neighbours. An element the last frame leaves out, one at no
opacity or offstage, is `not_actionable`, with the check `visible` and the element's handle. One that is
painted past the edge of a scroll view is answered: it stands somewhere, whoever sees it.

The content is found from the element because it has no handle of its own: a button's label is part
of the button's node in the semantics tree.

### §2. What is measured is what is drawn

The boxes are those of the frame's commands, by the render object that recorded them
(`PipelineOwner::standing`, `audit::backdrop::drawn_by_each`). A wrapper that draws nothing is a
cause and never a box, and one whose drawing is a strip or a corner of what it holds, as the thumb a
scroll bar draws over its list, is drawn beside it, not around it. A shadow and a blurred shape are
left out. A text is as wide as its letters, since one laid out wider stands where its alignment puts
them, and as tall as its lines, which is
what a layout centres. How far the letters themselves are from the middle of the lines, from the
capitals to the baseline, is said beside it (`letters_below`, `ShapedParagraph::letters`): the box CSS
names `text-box: trim-both cap alphabetic` (<https://www.w3.org/TR/css-inline-3/#text-edges>).

### §3. A distance is a sum, a term for each step up the tree

From the content up to the box around it each parent placed its child, so the distance between two
centres is the sum of each child's centre from its parent's, whatever stands between, a scale and a
turn included. A term is the parent's that placed the child, and is answered as a `Shift`; a gap
comes apart in the same way into `GapPart`s. A term under a twentieth of a pixel is left out, and so are
the smallest where more than twelve objects had a share.

A `LayoutPart` names the render object, its kind, the measures its `Inspect` writes that are not the
default, and the line of the application that made it, in a build that keeps creation sites. Only
measures, choices, sizes, offsets and insets are written: no text the application shows is in an
answer, nor a count, since where the caret stands in a field says how long the password in it is. A
trace replaces them all the same (ADR-0241 §4).

### §4. A model reads it as lines

`flui mcp` and `flui drive` write a `LayoutReading` as text (ADR-0486 §1), the distance first: only
the gaps that differ from the usual one are taken apart, or one of them where all are alike.

### Consequences

- Good, because the answer to "why is it off" is the line to edit.
- Good, because a custom render object is explained with no code of its own.
- Bad, because a custom layout is named as the cause without its reason: that it put the child
  there, not why.
- Bad, because what a row is, is inferred from what stands beside what, not from an axis the
  layout states.
- Neutral, because a motion track is read at rest, as the audits read it.

### Confirmation

`flui-testing`'s `scenario_layout` holds the numbers and the causes over screens built from widgets,
and that the terms add up over every nesting of three out of six wrappers. `flui-driver`'s
`where_an_element_stands_is_a_few_lines` holds what a model reads.

## Pros and cons of the options

### 1. Every element's facts as a list

- Good, because one answer serves any question.
- Bad, because the reader finds the pair and does the subtraction, on hundreds of lines.
- Bad, because `inspect.render_tree` is that list.

### 2. The distance and the shares

- Good, because it is small and says what to change.
- Bad, because a question it does not foresee needs a new part of the answer.

### 3. Expectations alone

- Good, because a check is what a test wants.
- Bad, because a model that does not know what is wrong has nothing to state.
- Neutral, because it needs 2 to say why one does not hold.

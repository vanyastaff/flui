# ADR-0486: A tool answers a model in lines of elements, and with an image in the window's points, each within a budget the call may set

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Revised:** 2026-12-29 (§1: `LayoutReading` of [ADR-0582](ADR-0582-an-elements-place-is-answered-as-a-distance-and-whose-doing-it-is.md) is written as lines too)
- **Revised:** 2026-12-23 (§1: an element's line and `Row::text` take the run its handle is of, ADR-0502)
- **Supersedes:** [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  §10 only for the output schema and the structured content of an answer that holds elements, the
  size of a screenshot's image, and the rows `destructiveHint` and `openWorldHint` of its table
- **Related:** [ADR-0238](ADR-0238-flui-driver-protocol.md) (the outline as the default reading);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) (a tool is a
  row of the method table)
- **Sources:** the Model Context Protocol revision 2026-07-28, `server/tools`
  (<https://modelcontextprotocol.io/specification/2026-07-28/server/tools>); Playwright MCP's
  snapshot page (<https://playwright.dev/mcp/snapshots>); Claude's vision documentation on
  coordinates
  (<https://platform.claude.com/docs/en/build-with-claude/vision-coordinates>), all read on
  2026-12-23

## Context and problem statement

`flui mcp` answers a call with the method's output as `structuredContent` and once more as JSON in
a text block, and lists an output schema for every tool (ADR-0421 §10). What that costs a model,
measured on the scenario applications of `flui-driver`:

| | Bytes |
|---|---|
| A window of 88 elements as JSON, in a result twice | 2 × 15 250 |
| The same window as the outline's lines | 6 875 |
| `tools/list` with the core tools | 80 563 |
| of it, the output schemas of the tools that answer with elements | 47 700 |

A tree has no bound either: a list of ten thousand rows is ten thousand elements of context. And a
screenshot is sent as the surface holds it. On a display of scale 2 a pixel of it is half a point
of the window, and an image larger than the model reads is scaled down on the way, so a point read
off the image is not a point a tool takes.

What should a tool answer a model with, given that the reader is a model and not a program?

## Decision drivers

- The reader pays for every byte, on every later turn of the conversation as well.
- What is left out is said, with the way to read it. A model that cannot tell a cut tree from a
  whole one acts on what it does not know.
- A number read from an answer goes into the next call as it stands.
- One text for `flui mcp` and `flui drive`, so what a person reads is what a model read.
- A program that wants the tree has the protocol (`flui-driver`) and `flui drive --json`.
- MCP asks a tool with an output schema for structured content that conforms to it, and one that
  returns structured content to send its JSON as text too. Both are optional.

## Considered options

For elements:

1. Structured content and its JSON as text, with an output schema.
2. The outline's lines alone, whole.
3. The outline's lines alone, within a budget of tokens, spent level by level.
4. The lines as text, and the JSON as structured content for the client.

For an image:

5. The surface's pixels, with its scale beside them.
6. The surface's pixels, cut into tiles a model reads whole.
7. The window's points, scaled down once more where a model would not read them all.

For the hints:

8. From the row's own effect: `element.tap` changes the app and is not destructive.
9. From what the application may do when it is acted on.

## Decision

Chosen options: 3, 7 and 9.

### §1. Elements are lines, within a budget

An answer of the types `Tree`, `Matches`, `ActOutcome`, `WaitOutcome` and `LayoutReading` (whose lines
are ADR-0582 §4's) is one text block. An
element is the line the outline gives it, `- button "Save" [ref=e12] [actions=invoke]`, in every
answer alike, and the handle in it is what the next call takes: `e12@7f2m`, with the mark of
its run (ADR-0502). What an action or a wait says
beside its elements is one line of JSON above them. Such a tool has no output schema and its result
no `structuredContent`, except a refusal, which is the protocol's error object in both.

```rust
// flui_driver::rows
impl Row {
    /// The answer as text, its elements within so many bytes; `None` where it holds none.
    pub fn text(&self, answer: &Value, run: Option<RunMark>, budget: usize) -> Option<String>;
}
// flui_protocol::tree
pub fn outline_within(roots: &[Node], run: Option<RunMark>, max_bytes: usize) -> Outline; // text, left_out, cut_texts
```

`window_snapshot` takes `max_tokens`, 8000 when left out; the answers of the other tools are held
to the same 8000. A token is taken for 3 bytes of an outline. The budget is spent on the elements
before their texts. A name or a value is as long as the application made it, the value of an open
document the document itself, so where the elements do not fit, the longest texts are cut, all to
one length and none below 200 bytes, each followed by `… 4812 more characters` and whole again when
its element is read alone with room for it. Only when that is not enough are elements left out,
breadth first, so
a tree that does not fit loses its deepest elements and keeps its shape, and an element that lost
some says how many and under which handle to read them: `- … 96 more inside e2`. `max_tokens` is
the server's parameter, not the protocol's: the application answers with the whole tree, and the
command line, whose reader pays nothing, asks for no budget.

Every other answer keeps ADR-0421 §10's form: `structuredContent` that its output schema describes,
and the same JSON as text.

### §2. A pixel of an image is a point of the window

`window_screenshot`'s image is scaled to the window's logical size, and then down once more until
the model reads all of it as sent: at most 1568 pixels on its longer side and 1568 patches of
28 by 28, the limits of Claude's standard tier, or 2576 and 4784 for a call whose `max_tokens` asks
for more than 1568. The answer's `width`, `height` and `scale` are the sent image's, and `scale` is
its pixels to a point of the window: 1 for most windows, so a point read off the image is the point
a tool takes, and else what to divide by. The pixels of a part of the window start at the corner of
the answer's `region`, the part that was asked for and is inside the window (ADR-0472 §4). The
scaling averages the area each pixel covers, weighted
by alpha.

`flui drive window screenshot -o` writes the surface's own pixels, since a file has no reader with
a limit.

### §3. A hint says what the application may do

| Hint | True when |
|---|---|
| `destructiveHint` | the call may change the application |
| `openWorldHint` | the call may change the application |

The application is a stranger to the server. A tap may delete a document or send a message, and a
client that asks a person before a destructive call would otherwise let it through unasked. A read
has neither hint, so a session that only looks around is not interrupted.

A row that needs an authority reaches past the application the server was started for, and is a tool
only where the person granted it (ADR-0421 §9).

### Consequences

- Good, because the window of 88 elements costs 6 875 bytes instead of 30 500, and `tools/list`
  31 969 instead of 80 563.
- Good, because the elements of an answer take at most the bytes its call allows, 24 000 where it
  says nothing, whatever the window holds. What an act or a wait says of itself, and the notes that
  say what was cut, are a few lines beside them.
- Good, because a point read off a screenshot is a point to tap, at any display scale.
- Bad, because an MCP client that renders or validates structured content gets none for these
  tools. It has the lines; a program has the protocol.
- Bad, because an image in points shows none of the finer detail a display of scale 2 draws. What
  the limits take from a large window, a `region` of it or a larger `max_tokens` gives back.
- Bad, because a client that asks a person before each destructive call now asks before each tap.
  `--read-only` and the client's own allow list are the ways to say yes once.
- Neutral, because the limits of an image are one vendor's. Another vendor's larger limit loses
  detail and nothing else.

### Confirmation

- `every_answer_that_holds_elements_is_written_as_lines` goes over the method table: a method whose
  output is one of the five types, or the `Trail` of
  [ADR-0496](ADR-0496-an-act-answers-with-the-application-code-that-ran-for-it-and-a-mark-is-a-line-a-developer-adds.md),
  has no output schema and has a text, and every other has a schema.
- `elements_are_read_as_lines` holds each form, `elements_are_read_within_a_budget` the bound, what
  a cut says and that the whole is reached from it, `a_long_text_leaves_room_for_the_other_elements`
  that texts give way before elements, `an_answer_of_an_unknown_form_is_passed_on_within_the_budget`
  the bound of an answer a newer application sends, and
  `with_no_flag_the_core_methods_are_the_tools` the size of the core list.
- `a_screenshots_pixel_is_a_point_of_the_window` holds the size and the scale at display scales of
  0.5, 1, 1.5 and 2, and the limits at both tiers, for each method that answers with an image.
- `every_tool_is_described_by_its_method` holds the hints against the method table.

## Pros and cons of the options

### 1. Structured content and its JSON as text

- Good, because a client can check it and render it.
- Bad, because the model pays for the tree twice, for the schema on every listing, and for quotes,
  braces and key names in every element.

### 2. The lines, whole

- Good, because nothing is ever missing.
- Bad, because one window can fill a model's context. Playwright MCP answers this way and offers a
  `depth` and a `target` to a model that knows to ask, which it learns after the first large page.

### 3. The lines, within a budget

- Good, because the bound holds without the model's help, and the first level is there whatever the
  window holds.
- Bad, because an element a model looks for may be under a cut; `element_locate` finds it without
  reading the tree.

### 4. Lines for the model, JSON for the client

- Good, because both readers are served.
- Bad, because a client may give a model either or both, and MCP asks that the text of structured
  content be its JSON. The common clients pass on the structured form when there is one.

### 5. The surface's pixels

- Good, because nothing is lost before it is sent.
- Bad, because the model has to divide by a scale it is told in the text, twice where the image was
  scaled down on the way, and does not know by how much.

### 6. Tiles

- Good, because each tile is read at full detail.
- Bad, because a window costs four or more images, and a point is a tile's corner plus an offset.

### 7. The window's points

- Good, because the image and the tools share their coordinates.
- Bad, because of the detail a dense display draws, which it gives up.

### 8. Hints from the row's own effect

- Good, because the row is exact about what the driver does.
- Bad, because it answers a question nobody asked: the person wants to know what the tap does.

### 9. Hints from what the application may do

- Good, because it is true of an application the server knows nothing of.
- Bad, because every act reads alike, a harmless tap beside a deletion.

# ADR-0497: The app writes a locator for an element, and a trace holds one beside the handle an act is aimed at

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0241](ADR-0241-driver-trace-format.md) §7 only (the clause that makes a comment of
  every command that names an element by a handle of the recorded run)
- **Related:** [ADR-0238](ADR-0238-flui-driver-protocol.md) §4 (what a locator is and where it is
  resolved);
  [ADR-0241](ADR-0241-driver-trace-format.md) (the trace, its redaction, its replay and its generated
  test);
  [ADR-0240](ADR-0240-semantics-identifier.md) §4 (an identifier is unique among siblings, not in a
  window);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) (how a method is
  named);
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §7 (the drive
  session whose calls a trace holds);
  [ADR-0486](ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md)
  (an agent reads and names elements by handles)
- **Sources:** `microsoft/playwright` at `v1.63.0`, `packages/injected/src/selectorGenerator.ts`

## Context and problem statement

An agent reads a window as lines (`- button "Save" [ref=e12]`) and acts by the handle in them. The
handle is the shortest name and the exact one: it cannot come to mean another element between the read
and the act. It is also of one run. A trace of such a session replays, since a replay pairs the handles
its own answers mint with the recorded ones, but only where an answer named the element, and the test
written from it had a comment in place of every act:

| What was done in a drive session | What `trace::codegen` wrote of it |
|---|---|
| `element tap --name Save` | `driver.main_window()?.locate(Locator::named("Save")).tap()?;` |
| `window snapshot`, then `element tap e12` | `// not generated: it names an element … by the recorded run's handle` |

The second is how an agent works. How does what was done by a handle become something another run can
do?

## Decision drivers

- An agent goes on naming elements by handles, and nothing is asked of it for the sake of a test.
- A locator that is written matches the element alone: one that is ambiguous, or that finds another,
  is worse than a comment.
- It reads as what a person would have written, since a person keeps the test.
- One rule for what an element is called, wherever it is asked for: a trace, an inspector, a tool.
- A session that keeps no trace pays nothing.

## Considered options

1. The app derives a locator from an element, on request
2. The driver derives it from the snapshot that named the handle
3. Every act answers with a locator of what it acted on

## Decision

Chosen option: 1.

### §1. `element.locator`

```rust
ElementLocator = "element.locator", Agent(window), ReadOnly, leaves nothing, Record,
    LocatorParams => DerivedLocator;

pub struct LocatorParams { pub element: ElementRef }
pub struct DerivedLocator { pub locator: Locator, pub revision: TreeRevision }
```

It answers with a locator that `element` alone matches in the tree of `revision`, without the element's
window. An element the tree does not show is `not_found`, and one that has left it `gone`, as for a
read. It is in the `record` tier: a model that works by handles has no use for it.

`SemanticsOwner::derive_locator_wire` derives it over the same outline `locate_wire` searches, in one
pass, so what it writes and what a search finds cannot differ by a frame or by a filter. In a build with
debug assertions it resolves its own answer and panics when that is not the element.

### §2. What an element is called

The first of these that the element alone matches:

1. its identifier; its role and name; its role and description; its role;
2. one of those with a text under it (`has`): the list item with "Alice" in it.

When none is its own in the whole window, the same within an ancestor these rules name (`within`), at
most three of them, the fewest first and then the nearest: the "Delete" of the list item with "Alice"
in it. When no ancestor helps, its place among those like it (`nth`) in the nearest ancestor that has a
name.

What a run changes is no name: not a value, not a state (`checked`, `focused`), nor what the tree shows
only while it holds the focus. A window's handle is the run's and is left out. A text of
more than 80 bytes under an element is a paragraph and names nothing.

### §3. A trace, its replay and its test

- **The row.** When a trace is kept, the driver asks for the locator of each element a command is aimed at
  by its handle (a `Target` of the protocol), just before it sends the command, and the command's row
  holds them by their place in the parameters: `"locators": {"/target": {"role": "button", "name":
  "Save"}}`. The parameters stay as the caller wrote them. An element with no locator (it went, or the
  app serves no `element.locator`) has no entry, and its command is sent all the same, to be refused in
  the app's words. A read that takes a handle and no locator (`element.actionability`, the `root` of a
  snapshot) has none either: nothing could be sent in the handle's place, and a test has no line of it.
- **Privacy.** A locator the app wrote quotes the app, where a locator the caller wrote is the caller's.
  A trace that keeps no text holds the first redacted (ADR-0241 §4).
- **The header** names the main window's handle (`window.id`), which tells an act in it from one in
  another window.
- **The test** (`trace::codegen`) acts on an element by the locator beside its handle, in the main
  window. A handle with none, one of another window and one whose locator is redacted stay a comment with
  the reason.
- **A replay** sends its own handle where an answer of it named the element, and the locator where none
  did. A redacted locator is not sent: the recorded handle goes then, as it does where there is no locator.

### Consequences

- Good, because a session an agent worked through by handles becomes a test with no further question to
  the agent.
- Good, because the rule sees the whole tree: a client that read a part of it, or a tree cut by a
  budget, cannot tell that a name is unique.
- Good, because the test says "the Delete of the item with Alice in it", and survives a reorder of the
  list.
- Bad, because a traced act by a handle costs one more round trip, 2 ms of the app's thread in a window
  of 9 981 nodes, where a search costs 0.8 ms.
- Bad, because a name that is unique when it is recorded may not be in a later version of the app: the
  test then fails as ambiguous and names the candidates.
- Neutral, because an unlabelled control is written by its place, which says that it wants a label.

### Confirmation

- `flui-semantics`' `derive` tests: the table of rules, and
  `a_derived_locator_finds_its_element_and_no_other`, which derives a locator for each element of
  generated trees and resolves it. The `agent_read` bench times both directions.
- `flui-runtime`'s `an_element_has_a_locator_that_finds_it_until_it_goes`.
- `flui-driver`'s `a_command_by_handle_is_written_with_a_locator_of_its_element`,
  `codegen_names_an_element_by_the_locator_its_trace_holds`,
  `codegen_writes_the_checked_in_test_from_a_trace`, whose test is compiled and run, and
  `a_replay_finds_an_element_no_answer_named_by_its_locator`.
- `flui-cli`'s `cli_drive_trace` tests: a session's trace, the test written from it and its replay.

## Pros and cons of the options

### 1. The app derives it, on request

- Good, because the app has the whole tree, at the revision the act runs on.
- Good, because an inspector and a tool that writes tests by hand ask the same question.
- Bad, because the protocol grows a method, and an app older than it answers none.

### 2. The driver derives it from the snapshot that named the handle

- Good, because the protocol does not change.
- Bad, because the driver has what its caller read: a part of the tree (`root`, `max_nodes`,
  `max_tokens`), or one match of a search. Uniqueness in a part says nothing of the window, and reading
  the whole window before each act costs more than one derivation.
- Bad, because the tree may have changed since.

### 3. Every act answers with a locator

- Good, because it is one round trip.
- Bad, because every act pays for it, traced or not, and a model reads it each time.
- Bad, because the element may be gone when the act answers: a "Delete" deletes its own row.

## More information

- Playwright's recorder and its MCP server's `browser_generate_locator` derive a selector in the page
  the same way, and its order is close to §2's: a test id, then role and name, then text. It differs in
  the search: it scores candidates and queries the document again for each candidate under each parent,
  and falls back on CSS paths. An outline in document order answers "is it the only one under this
  ancestor" by a binary search in the list of those that meet a criterion, so the whole derivation is one
  walk of the tree.
- To revisit when an element's test wants a text matched loosely (a name with a count in it): the rules
  write exact matches alone.

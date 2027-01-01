# ADR-0640: A value worked out from others wakes its readers only when it changed

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0549](ADR-0549-a-reactive-read-is-an-edge-of-one-ledger-and-a-field-of-a-model-is-a-bit-of-its-source.md)
  (the ledger an element's read is an edge of, and the 64 bits an edge carries),
  [ADR-0074](ADR-0074-realm-scoped-signals.md) (signals and what a build may not do),
  [ADR-0075](ADR-0075-derived-state-and-effects.md) (effects, not decided here),
  [ADR-0423](ADR-0423-a-controls-state-colours-are-read-at-paint.md) (a colour read at
  paint), [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (the
  first panic is kept)
- **Sources:** `stackblitz/alien-signals@113f581`, `leptos-rs/leptos@d6456ab`, read for the
  algorithms; the numbers are FLUI's own

## Context and problem statement

A signal read in `build` rebuilds the element that read it. Three needs of an application were not
met by that alone:

- A **derived value**, such as "may the form be saved". Its reader had to read every field and was
  rebuilt by every keystroke, though the answer stays the same.
- **Which row is selected.** Each row that asked was rebuilt by every change of the selection: 5.26 ms
  for 3000 rows, of which two show anything new.
- A read in **an element of its own**. It needed a view type for each text, so the short way was to
  read in the page, which costs 4 to 7 times as much for 200 rows (390 against 61 µs).

How does a changed value reach only what shows it?

## Decision drivers

- No reader ever sees two generations of one source, also in a diamond.
- A write runs no application code but the writer's.
- A value nobody reads costs nothing but its memory.
- A panic in the application's closure leaves the graph whole and shows where the value is read.
- A graph with no computed value pays nothing that can be measured.

## Considered options

1. A computed value is a source of the same arena. A write marks what is behind it, a read or the
   drain works it out.
2. The same, worked out inside the write.
3. A read checks versions of everything below it, with no edge from a source to a computed value.
4. Signals read at paint or written straight into render objects, with no build.

## Decision

Chosen option: 1.

### §1 The value and its edges

`ctx.computed(|s| …) -> ReadSignal<T>` with `T: PartialEq`, owned by its element;
`Reactive::computed` and its `try_` and `_owned_by` forms make one for the graph. The handle is the
one an input already takes, so a widget that reads a `ReadSignal` does not know which kind it has.
An element's read is an ordinary edge of the ledger. The edges between sources are in
`reactive/computed.rs`: each computed value lists what its last run read, and each source the
computed values that read it, with the position of each in the other, so a read is added and dropped
in O(1).

### §2 A write marks, a read or the drain works out

A write walks the computed values behind its source and marks them: outdated where the written
fields meet the fields read, unverified further on. The walk stops at a value that is behind
already. A computed value that an element reads is listed, and the mark is admitted as any other.

An outdated value runs when it is read. An unverified one first brings each computed value it read
up to date, in the order it read them, and runs only if one of them changed. Before the drain's
fan-out, each listed value is brought up to date, and one whose result differs marks its source in
the ledger, which wakes its readers in that same fan-out.

### §3 What the closure may do, and what its failure does

The closure, `PartialEq` and the destructors run with nothing of the graph borrowed. A write or a
creation from any of them is `SignalError::WrittenDuringCompute` or `CreatedDuringCompute`, in every
graph of the UI runtime: a destructor that wrote a source would make its value run without end. A
source may be released there; a value keeps no edge to a slot that left.

A value that reads itself gets `SignalError::Reentrant`. A refused read adds no edge, so a closure
that goes on after that error is not told when the cycle ends.

A run that panics keeps the edges of the last run and joins to them those it reached. It marks its
readers once, so each meets the panic in its own build, where an `ErrorView` stands in for it. A
read of a failed value runs it again. The next result after a failure reaches the readers even when
it equals the one before the failure. A graph read that panicked subscribes its reader
(`read_typed`). A panic of the old value's destructor is logged and raised, since the new value is
in place and nobody meets it again.

### §4 One selected key

`ctx.selected_key(Some(key)) -> SelectedKey<K>`. A row asks `selected.is(ctx, &key)`, a callback
calls `select` or `deselect`. The key's hash picks one of the 64 bits an edge carries, a row reads
its bit, and a change marks the bits of the key that leaves and the one that comes. About one row
in 32 is rebuilt, and no table of keys exists.

### §5 A read in an element of its own

`SignalBuilder::new(|ctx| …)` of `flui-widgets` builds its child in an element of its own.

### Consequences

- Good, because the selection of one of 3000 rows costs 1.18 ms in place of 5.26 (200 rows: 71 µs
  in place of 263), of which 0.85 ms is the repaint of the column and no build.
- Good, because a reader of a computed value is left alone while the result is equal.
- Good, because a build that reads a signal costs the same: 59 µs for one dot of 200, before and
  after.
- Bad, because a computed value reads all its sources again at each change: 110 µs for 3000.
- Bad, because a result that changed is one allocation.
- Bad, because a run that fails in the drain runs once more in the build of its reader.
- Bad, because reads nest on the stack: a chain of values, each first read through the next, takes
  stack for each link. It grows from the heap (`flui_foundation::ensure_stack`; 10 000 links are
  tested), except on wasm32, where the depth stays bounded by the stack there is.
- Neutral, because a closure that reads something other than a source (a cell, the clock) is not
  told when that changes.

### Confirmation

- `crates/flui-view/tests/computed_values.rs`: the diamond, equal results, changing reads, fields,
  refusals, a cycle, a panic and the value after it, release, and random graphs against a model
  that works everything out anew.
- `crates/flui-widgets/tests/computed_and_selected.rs`: what is rebuilt, and when.
- `read_scope::selected_key` tests that keys which count up spread evenly.

## Pros and cons of the options

### 1. Mark at the write, work out at the read or in the drain

- Good, because several writes in one handler run a value once.
- Good, because a callback that writes and then reads gets the new value.
- Bad, because a write walks the computed values behind its source, once until the next read.

### 2. Work out inside the write

- Good, because nothing is ever behind.
- Bad, because twenty writes run a value twenty times, in the writer's stack, and a diamond needs an
  order of its own. The prototype ADR-0075 describes did this and indexed past the end of a list.

### 3. Versions checked at the read

- Good, because a write is one store.
- Bad, because the drain cannot know which elements to wake without asking every computed value
  that has a reader, at every write.

### 4. No build at all

- Good, because it saves the build of the reader.
- Bad, because that build is about 2 % of the frame: 14 thousand of 654 thousand instructions for
  one dot of 200. ADR-0423 stays the way for a colour that animates.

## More information

A per-key table of signals, as Leptos's `Selector` keeps, rebuilds exactly two rows and holds an
entry for each row. Worth another look when a row costs so much that 94 of 3000 are felt; until
then a row can read `ctx.computed(move |s| selected.is(s, &key))`, which rebuilds exactly two.

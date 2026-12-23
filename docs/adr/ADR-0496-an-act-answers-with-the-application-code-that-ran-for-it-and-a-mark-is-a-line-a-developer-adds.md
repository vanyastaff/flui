# ADR-0496: An act answers with the application code that ran for it, and a mark is a line a developer adds

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Related:** [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  (how a journal is read and a method is named);
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) (what an act
  promises to answer by);
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md)
  (a build no agent serves pays nothing);
  [ADR-0242](ADR-0242-typed-inspect-and-tracing-conventions.md) §7 and §9 (`tracing` is the one
  instrumentation API, and creation sites);
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no process-global state);
  [ADR-0486](ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md)
  (how an answer reads as lines)
- **Revised:** 2026-12-23 (§2: an entry of the trail is a handle, `t47`,
  [ADR-0502](ADR-0502-a-handle-a-front-end-shows-carries-a-mark-of-its-run.md))

## Context and problem statement

An agent that taps a button learns that the tap was delivered. It does not learn whether any code of
the application ran. Measured on the counter example under X11:

| What was done | What `flui drive` answered |
|---|---|
| `element tap` on the button | `{"effect":{"kind":"ran"},…}` |
| `element tap` on a label no handler watches | the same |
| `input press-keys F5` that nobody handles | the same |

Without that, an agent compares screens, reads the source again, or adds prints and restarts. A
debugger answers the question and stops the application to do it: under LLDB a breakpoint on the
handler froze the agent's own endpoint, the tap timed out after 20 s and the next command after 10 s,
because one thread runs the application's handlers and answers for its windows.

How does whoever drives an application learn which of its code ran, and how do they ask about a place
the framework does not see?

## Decision drivers

- The answer comes with the act that caused it, not in a second call the agent has to think of.
- "Nothing ran" is said only when nothing did. An answer that misses a handler sends the reader the
  wrong way.
- No edit of the application for what the framework can see by itself.
- No cost in a release build, and no process-global state.
- The application keeps running.

## Considered options

1. A typed trail of what the framework calls, and `mark!`, a `tracing` event, for the rest
2. Everything through `tracing`
3. Breakpoints: a debugger, or a pause of FLUI's own
4. Prints an agent adds and removes

## Decision

Chosen option: 1.

### §1. The trail

`flui_foundation::trail::Trail` is a bounded journal of what ran for the application, one for the
process, owned by the host that serves an agent (`DevAgentHost`) and handed to each window it
serves. An entry says what ran, where in the source, and in which window where one is known:

| Entry | Written when | Its place |
|---|---|---|
| `handler` | a callback given to a widget, or a closure the application opens a write with (`WriterSource::write`), is about to run | the line that gave it: the caller of `on_pressed`, or of `write` |
| `key` | a key other than a modifier went down and was offered to the focused widgets | none; it says whether one took it, and never which key |
| `write` | a signal took a value | the line that wrote, and how many elements read the signal |
| `build` | a view was built again for a cause of its own, not because its parent was | the line that made the view, where its type keeps one (`#[view(site)]`); its name always |
| `mark` | `mark!` ran (§3) | its line |

A handler is written before it runs, so one that panics or never returns is in the trail. The type in
its entry names the function: `notes::Home::build::{{closure}}` is written in that `build`.

A widget keeps the callback it was given in a `flui_view::handler::Handler`, which remembers the line
that gave it and is called through `Handler::enter`, which writes the entry. The line comes from
`#[track_caller]` on the widget's builder. A builder without it would name its own line; in a build
with the `testing` feature `Handler::new` panics then, since a callback that is not the framework's
was given at a line that is.

A write opened by the framework's own code that enters no `Handler` is an entry too, under the
framework's name: a widget that keeps a callback bare shows as one, not as silence.

The trail holds the last 4096 entries. It is written while an agent is attached, through the reactive
graph that every handler, write and build already holds. A build that keeps no creation sites (a
release without the `driver` feature) has no such code: `CreationSite::KEPT` is the gate, and
`flui-app`'s `driver` feature turns it on.

The framework's widgets give each other callbacks and write signals too. An entry of the framework's
own code, told by the package its type or its file names, is counted and left out unless the reader
asks for it. The read that goes past it counts it, and no other.

### §2. How it is read

An act's answer (`ActOutcome`) carries `trail`: the entries of its window, and those of no window,
from before its first input to the frame its reading waited for. That is what ran in that time, and
not a proof of cause: an entry of a timer that fired meanwhile is among them.

`app.trail` reads the whole journal by ADR-0403's rule: `since` and `max_entries`, answered with
`entries` and `dropped`. It is answered by the agent's service without a turn of the application's
thread. A handler that never returns times its act out, and `app.trail` still names it. An act that
fails has no trail in its error for the same reason: `app.trail` has it.

Entries that are alike in one answer are one entry with `times`, at the place of the last, so a drag
of 60 moves is four entries and not 180, and the last `id` is still the next `since`. An act carries
at most 32 of them and says how many it left out. A text that the budget of a model cut (ADR-0486) may
have lost an entry that ran before one it wrote, so it names the entry the part began after, and how
many entries to ask for.

An act with no handler and no key taken is called unhandled (`Trail::is_unhandled`) only when that is
known: not when entries were dropped or left out, nor while input of the window still waits, a gesture
for its time or for a double tap's second tap, a wheel for its end, a pointer's event for the frame it
is for. What the trail does not see is a callback the framework calls without an `EventContext` (a
recognizer used without a widget, a timer, a future): one shows by the write it opens, or by a mark.
The text of an answer (ADR-0486) therefore says that no handler of the application *was seen to run*:

```text
ran, up to entry t47@7f2m, 6 of the framework's own left out:
- handler notes::Home::build at src/lib.rs:46:26
- write at src/lib.rs:47:19, 1 reader
- mark count = 4 at src/lib.rs:48:9
- build notes::Home
```

A trace of a run (ADR-0241) keeps an act's answer without its `trail`: the lines are one build's, which a
replay on the next would call a divergence, and a mark says whatever its author wrote.

### §3. `mark!`

```rust
flui::mark!();                       // reached
flui::mark!(count, user.name);       // count = 4, user.name = "Ann"
flui::mark!("loaded {} rows", n);
```

It takes any `Debug` value by reference, answers nothing, and works wherever code runs: a plain
function, another thread. In a build without debug assertions it expands to code that never runs, and
its arguments are not evaluated.

It is an event of `tracing` on the target `flui.mark`, at the level `INFO`. The subscriber FLUI
installs writes it to the platform's log like any other event, so a person who presses the button
reads it in the terminal of `flui run`, and its layer `flui_log::marks::layer` adds it to the trail the
layer holds, which the host serving an agent takes as the application's. An application that installs
a subscriber of its own adds that layer to it. Where a mark cannot be in the trail an answer says why
(`marks_unseen`): the build compiled marks out, the subscriber lacks the layer, or it is not known.

A mark's text is published to a device's log, where a `tracing` field of a user's data would be
withheld: a developer adds the line to read the value, and no released build says one.

### §4. In the terminal

The entries other than marks are events of the target `flui.trail` as well, at `DEBUG`, the
framework's own at `TRACE`. `flui run --trail` shows them, by adding the target to `RUST_LOG`, in a build
with debug assertions and in one an agent drives. A subscriber that panics keeps no handler from running
and no entry from the trail.

### Consequences

- Good, because the answer to "did my handler run" is in the answer to the tap, and "nobody handled
  it" is a statement and not a guess.
- Good, because a hung handler is named while it hangs.
- Good, because a mark is live in about a second through a hot reload, and the state stays.
- Bad, because every builder that takes a callback needs `#[track_caller]` and a `Handler`. A test
  that gives it one fails without the first; nothing notices a callback kept without the second.
- Bad, because each handler keeps the place that gave it, 8 bytes in a build that keeps sites.
- Neutral, because an act that goes through the operating system's own input has no `trail` in its
  answer; `app.trail` has it.

### Confirmation

- `flui-runtime`'s `agent_trail` contracts: a press names the application's line, its writes and its
  build; an input nobody takes, a key somebody takes, a gesture that still waits, a scroll and a
  context menu's presenter each say so. In `agent_service`, `app.trail` is answered without a turn of
  the owner.
- The facade's `agent_trail` tests: a tap on a Material button lists the application's lines with a
  mark between the handler and the write, and counts the button's own; without the layer an answer
  says so.
- `flui-testing`'s `trail` tests: a write the application opens is named before it runs, the levels of
  the log, and a subscriber that panics.
- `flui-foundation`'s `trail` tests: the bound, `since`, `max_entries`, entries that are alike, and
  which code is the framework's. `flui-log`'s `marks` tests: the layer takes marks alone, whatever
  the sink's filter says.
- `flui-driver`'s `mcp` tests hold the lines a model reads.
- The `test-without-agent` job builds without the agent.

## Pros and cons of the options

### 1. A typed trail, and `mark!` as an event

- Good, because it works whatever subscriber the application installed, and in parallel tests.
- Good, because an entry has its window and its types, and no string is parsed.
- Bad, because there are two ways in: the graph for what the framework calls, a layer for marks.

### 2. Everything through `tracing`

- Good, because it is one mechanism, and ADR-0242's.
- Bad, because an application with a subscriber of its own gets an empty trail, which reads as
  "nothing ran".
- Bad, because a subscriber is one for the process, and parallel tests share it.

### 3. Breakpoints

- Good, because a debugger sees every variable, and an agent can already use one.
- Bad, because the application stops, and with it the endpoint the agent drives it through.
- Bad, because the development profile keeps line tables and no variables.

### 4. Prints an agent adds and removes

- Good, because it needs nothing. Cursor's debug mode works this way.
- Bad, because the agent has to know where the code goes before it asks where it goes.
- Bad, because a print is not tied to the act that caused it.

## More information

- Jetpack Compose 1.13 records why a composable was recomposed, down to the state write, for its
  Android Studio profiler; Chrome DevTools' MCP server sets logpoints by line. Neither ties what ran
  to the input an agent sent.
- To revisit when a mark is wanted at a line without an edit of the source: the image a hot reload
  builds can be compiled from a changed copy of the file.

# ADR-0526: An agent does an operation with some fields of its intent set otherwise

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-24: §5 names the one type a press is and what a control that draws around it does, §6 how the samples of an exploration
  are shared out and what a refusal of them is, and the Confirmation holds the absence of a JSON reader by the manifest and not by a build
- **Supersedes:** [ADR-0023](ADR-0023-actions-shortcuts-seam.md) for the clause of §3 that an `Intent` is a marker only (§1);
  [ADR-0216](ADR-0216-gesture-alternatives.md) for the clause of §3 that every path performs the intent as it is filled only, which is
  true of every path a person has (§3); [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) for the clause of §2
  that a control's description reads no bound action only, which is true of a control given a closure (§5)
- **Related:** [ADR-0023](ADR-0023-actions-shortcuts-seam.md) (`Intent`, `Action`, `Actions`),
  [ADR-0216](ADR-0216-gesture-alternatives.md) (a gesture's intent is a custom semantics action, a key and a control),
  [ADR-0080](ADR-0080-agent-protocol-desktop-contract.md) (the agent's vocabulary, `command` by label),
  [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) (a control has one switch),
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md) (what a binary without an agent
  links), [ADR-0241](ADR-0241-driver-trace-format.md) (what a trace keeps),
  [ADR-0242](ADR-0242-typed-inspect-and-tracing-conventions.md) (`ToValue`, `Value`)

## Context and problem statement

An agent reads the commands a screen reader is offered on an element and does one by its label (ADR-0080). The command does what
the application filled in: "Add Apples" adds one. Twelve take twelve calls, each answered with a changed tree.

The command carries more than its label. A `GestureCommand` holds an `Intent`, a value whose fields say what to do, and `Actions`
binds the code that does it. So the operation has parameters already; an agent cannot see or set them. A button has none: it takes
a closure, and an agent, a test and a shortcut each reach the operation behind it by another way.

| Others | What the author writes | What goes wrong |
|---|---|---|
| WebMCP, imperative | `registerTool({name, inputSchema, execute})` beside the page | a second declaration, which drifts from the page (webmachinelearning/webmcp#91, WebKit/standards-positions#670) |
| WebMCP, declarative | `toolname` on a `<form>`, whose fields are the schema | only what is a form is a tool |
| Flutter `mcp_toolkit` | `addEntries` with a schema and a closure | an entry says nothing of the screen it belongs to |
| Apple App Intents | a type with `@Parameter` fields; `Button(intent:)` performs one with its fields filled | the closest to this record: one value for the button and the assistant, and the system asks for what is not filled |
| Zed's GPUI | `#[derive(Action)]` over serde and schemars | each action's JSON reader and schema are linked into the application |

How does an agent do an operation with values of its own?

## Decision drivers

- One declaration: the agent does the operation the button, the key and the screen reader do, through the same code.
- What a person is offered and what an agent is offered are one list, with one gate.
- The application says which fields may be set, and everything else about the operation stays as it filled it.
- A wrong value is told before an action runs, all wrong ones at once, against the intent the interface holds now.
- An application that serves no agent pays bytes, not libraries.

## Considered options

1. The operation's own intent, with the fields the author opens set to other values and bounded by the intent itself
2. Option 1 with the bounds answered by the action that performs it
3. An element that holds the value and takes `set_value`, as a spin button and a date field do
4. A typed command beside the custom actions, offered to agents alone
5. Option 1 described by `serde::Deserialize` and `schemars::JsonSchema`
6. A registry of tools of the window
7. No arguments: one call carries a list of acts

## Decision

Chosen option: 1, because the operation is then declared once and its fields are what its action reads. Option 3 is there already
and stays the way for an element that shows the one value it holds: a page view, a zoom, a slider.

### §1. The author opens fields of an intent

```rust
#[derive(Clone, Intent)]
struct AddToBasket {
    product: ProductId,
    in_stock: u32,
    /// How many of them.
    #[argument(least = 1, most = self.in_stock)]
    count: u32,
    /// The day it is wanted.
    #[argument(parse, like = "2027-01-31", least = self.today())]
    day: Option<Date>,
}
```

A field marked `#[argument]` may be set by an agent. Any other is the application's: the row of the apples adds apples, whoever
asks. `impl Intent for T {}` stays the way to write an intent that opens nothing. The derive writes two provided methods of
`Intent`, both callable through `dyn Intent`:

```rust
trait Intent: Any {
    /// The open fields, each with what it takes and the value it holds.
    fn arguments(&self) -> Result<Vec<ArgumentForm>, WrongArguments> {
        Ok(Vec::new())
    }

    /// A copy with the given fields replaced; `None` where none is given, for which the caller performs `self`.
    fn with_arguments(&self, given: &ArgumentValues) -> Result<Option<Rc<dyn Intent>>, WrongArguments> {
        given.none_is_known()
    }
}

/// A type an open field may have (`flui-semantics`, re-exported as `flui_widgets::arguments`).
trait Argument: ToValue + Sized {
    /// What bounds a value: the type itself for a number, a count of characters for a text.
    type Bound: Argument;
    /// What an application lists the values by: the type itself, `str` for a text, those of `A` for an `Option<A>`.
    type Choice: ToValue + ?Sized;
    fn kind() -> ArgumentKind;
    fn read(given: Value<'_>) -> Result<Self, ArgumentError>;
}
```

`arguments` answers an error where a field is filled with a value out of its own bounds (§2, the gate).

- **Types.** `Argument` is implemented for `bool`, the integers of up to 64 bits, `f32`, `f64`, `String` and `Option<A>`.
  `#[derive(Argument)]` serves an enum of unit variants, as a choice, by the names its `Inspect` gives them. The filled value is
  the field's `ToValue`, the one an inspector shows, so there is no second set of conversions; a parsed field's is its `Display`.
- **`parse`** takes a field of another type through its `Display` and `FromStr`, and with `Option<T>` written so, through those of
  `T`, as clap's derive reads the type's spelling. `like` is one text it accepts, which the agent is shown; with neither it nor
  `one_of`, `parse` does not compile, since nothing else says how a date is written.
- **`least`, `most`, `one_of`** are expressions over `self`, of the field's own type and compared in it, a parsed one by its
  `PartialOrd` and `PartialEq`; for a text `least` and `most` count its characters. `one_of = self.sizes` is a list only the
  running application knows, and a parsed choice whose text does not read as that choice is left out of the form. A field without them
  has the bounds of its type.
- **An open `Option` left `None`** is a question the interface asks: "Remind me" opens a date picker where the date is `None`. An
  agent that gives the date gets what follows the picker. The action does both, as it reads the field.

What no bound can say is the action's to refuse: it answers `ActionOutcome::NotPerformed`, and the act is `declined`.

### §2. A node offers a form, and the values come with the call

What a node offers, a custom action or its click, has beside its label and its gate an `ArgumentForms`, a shared list that is empty
for a closure. A form is plain data: the name, the doc comment, `ArgumentKind` with its bounds, whether it may be `null`, and the
filled value. Neither the intent nor a function that makes one is on the node. The widget's handler holds the intent, as it does
today, and takes the values:

```rust
Semantics::custom_action_with(label, gate, forms,
    |ctx: &mut EventContext<'_>, given: &ArgumentValues| -> Result<ActionOutcome, WrongArguments>)
```

`ActionCall::CustomAction` carries the values to the owner's lane, where the handler's cell is. A screen reader's request carries
none, which is the filled operation. So there is one owner of the intent, its gate and its handler, and a node that is stale holds
only text.

- **Made in `build`.** The widget makes the forms where it makes the rest of its description; the author's bounds run there as any
  code of a `build` does.
- **Kept by the declared action.** The form is a part of the handler the custom action names in `SemanticsConfiguration` and goes
  with it through a merge. A read takes the form from the state it takes the label from, delivered or not yet flushed, so the two
  never disagree. A label stays the identity: two commands of one label are `ambiguous` as today.
- **Compared where the action is.** `RenderSemanticsAnnotations::set_custom_actions` says that the description did not change when
  label, handler and gate are the same; a handler is the same when what it runs and what it takes are, so a rebuild that changes no
  form changes nothing after it.

**The gate.** An operation is offered while its action is enabled for the filled intent and the filled values lie in their own
bounds. So a row of which nothing is in stock offers "Add Apples" to neither a person nor an agent, and nobody wrote that twice. An
operation whose filled value may be the one already shown, "Filter by done", is turned off by its action then, for both as well; its
author leaves the field a question or fills it with the value that comes next.

**The revision.** AccessKit knows a custom action's label alone, so a form that changed by itself changes no AccessKit node.
`OfferRecord`, what the last delivered update offered, keeps the forms to be compared with those of each node a flush examines, and
`publish_incremental` gets a third answer beside "nothing" and "delivered": a form moved, the adapter hears nothing, the revision
grows. A revision then counts what an agent may read differently, not what the platform was told, and `SemanticsOwner::revision` and
the crate's `ARCHITECTURE.md` say so. The delta an act answers with names such a node as changed, under the field of its actions.

### §3. One check, on the intent that is current

The agent's label is checked against the published tree and the offer's gate on delivery, as today. The values are checked once, by
`with_arguments` on the intent the handler holds when the call reaches it, after every borrow of the tree is released:

1. each name is an open field, given once;
2. each value is read into its field's type, into a copy of the intent;
3. the bounds of every open field are computed on that copy and checked there, so `least = self.from` holds for a `from` that came
   in the same call;
4. the action is asked once whether it is enabled for the made intent, and performs it; where it is not, the act is `declined`.

Whatever fails in 1 to 3 is `WrongArguments`: every wrong field with what was expected and what came, and the forms as they are now.
The act is refused `invalid_argument`, retry `never`, with no action run. An agent that read an older bound is told the present one
by the same answer, so no separate word for a stale form is needed. `Clone`, `FromStr` and the bounds are the author's code and run
where the action would: a panic in one is the answer a panicking handler has. A bound that follows a field whose value could not be read
is that of the filled value, and the answer names both.

A bound is what the interface says of the operation, not a lock on it. Of two calls before a frame, the second is judged by the
bounds of the build before the first, and the action, which reads the state itself, is what refuses it.

Rules a table test holds, one row each:

- an integer is a whole number, `12.0` too, over all of `i64` and `u64`; a client that keeps numbers as doubles is exact to 2^53;
- a float takes an integer, is judged after it was rounded to an `f32` field, and is never infinite or not a number;
- a text has at most 4096 characters where the author gives no other bound or list, and the whole object at most 64 KiB;
- `null` is a value of an `Option` alone, and a name left out is not `null`: it keeps the filled value;
- an empty object is no arguments, and the filled values given back are what no arguments do, also where the `Display` of a parsed one
  leaves out a part of it, but for a text the application filled in longer than a call may give;
- a range with its ends the wrong way round takes nothing.

### §4. What an agent reads and sends

`Node::commands` stays the list of labels. A sibling, `Node::forms`, holds the forms of the offers that have one, by the action they
belong to: `{"command": "Add Apples", "arguments": […]}`, or `{"action": "invoke", "arguments": […]}`. A client that does not know
the field goes on as before, so the change is an addition. An outline line shows a signature:

```
- group "Apples" [ref=e12@7f2m] [commands="Add Apples"(count: 1..=12 = 1, day?: text like "2027-01-31"),"Remove Apples"]
```

A kind is written `1..=12`, `0.0..=1.0`, `true|false`, `Small|Large`, `text(..=200)`; `?` behind the name marks one that may be
`null`; `= 1` is the filled value. What the program's source names, a number, a flag or a variant, is written bare. What came from
data, a choice of `one_of` or a filled text, is quoted, escaped and cut as a label is, so it cannot end the line it is in. At most 64
choices are listed, and how many more there are. The doc comments are in the JSON form and in a refusal.

`element.perform_action` takes `arguments`, an object, beside the action. `ArgumentKind` is `#[non_exhaustive]`, and a kind a client
does not know is read as `unknown`, for which it can keep the filled value.

`ArgumentForm`, `ArgumentKind` and `ArgumentValues` are plain types of `flui-protocol`, without its feature `serde`. What reads JSON
into them runs behind the runtime's agent (ADR-0402). A binary without an agent links of an intent the two functions of its derive.

### §5. A button that performs an intent

`RawButton`, the buttons of the design systems and a `Chip` have, beside `on_pressed` for a closure, `performs` for an intent:

```rust
FilledButton::new(Text::new("Add")).performs(AddToBasket { product, in_stock, count: 1, day: None })
```

It is a second method and not a wider `on_pressed`, because a closure's parameter gets its type from the `Fn` bound it is passed to,
and a trait over both would leave every closure to name it.

What a press does is one type, `Press`: a closure or an intent. `Press::host` builds the control with the press bound to the action above
it (`BoundPress`), or with none where that action is disabled, no `Actions` binds one or a field is filled out of its bounds. That is
its switch (ADR-0322 §2) and the gate of §2, so its look, its focus and its semantics follow one answer. It is built again when the
action above changes or its `enablement_changes` tells that the answer has, with nothing around it built. An intent no `Actions` binds is
told once in a build with debug assertions. A closure is given as it is, with no state of its own. A chip that can be deleted stays on
for that while its action is off, and is only not pressed.

The press, the key and the click perform it through the same chain, and the click offers the intent's form. A control that does something
around its press, a pressed look that holds, answers for its click itself (`Pressable`), so an agent's press with arguments shows what a
screen reader's click does. A tile, an `InkWell` and a custom control take a closure alone until one of them needs an intent: `Press` is
public, and a control that hosts one has all of this.

So an application opens an operation to an agent where it opens it to a person, and what it gains does not wait for an agent: a
button, its shortcut and its menu entry follow one gate.

### §6. The other callers

- Rust: `Element::command` and `Tester::command` take `impl Into<CommandCall>`: a label, or
  `CommandCall::new("Add Apples").with("count", 12)`. A click with the form of §5 is `semantics_action_with(ActionName::Invoke, …)`, with
  `ArgumentValues`.
- A trace that redacts (ADR-0241) goes by the place in the schema: every text, number and flag under `arguments` and under a node's
  `forms`, so a call's values, a form's bounds, choices, filled values and names, and all a refusal echoes, is replaced, since nothing
  on the driver's side tells a count from a code someone typed. The names a call gives its arguments by are kept, as the label of the
  command is: they are the caller's own words, and say what the step was. A replay refuses such a step as it refuses redacted typing,
  and a generated test names it as one it cannot do.
- An exploration does a command half of the time as it is filled, and a press that is, is a tap. The other half is shared out over each
  argument at each of its samples, the other arguments drawn: a failure at the end of one is found by the offer of its own, one that
  needs two by the draw. A sample is a place and not a value: the least, the most, one between, a text that is not ASCII, `null`. One
  that comes to what the argument is filled with is left out. The step keeps the places, and they are resolved against the form at each
  replay, so a step is still equal to itself and a run whose bounds moved goes on. Values the operation refuses together, a bound that
  follows another field among them, are a step that could not be taken; an operation refused with all it was given is named beside the
  controls nothing came of. A failure is shortened toward the filled values, so what is left
  is what matters, and its test gives the values it came to.

### Consequences

- Good, because nothing is declared twice: the arguments are fields the action reads, and a renamed one is renamed everywhere.
- Good, because an application that adds nothing keeps every command it has, and one attribute opens a field.
- Good, because an exploration tries an operation at its bounds without a line about it.
- Bad, because an operation that is neither a command nor a button's intent is still a series of presses.
- Bad, because the revision may grow without a call of the adapter, so whoever counts one by the other is wrong.
- Bad, because a bound that follows the application's state needs that state in the intent.
- Neutral, because a label that states the value ("Move down") reads wrong beside another one; such a field stays closed.

### Confirmation

- The compiler, by the fixture `open_field_of_no_argument` of `crates/flui-sdk/tests/ui/`: an open field whose type is no `Argument`,
  a `least` on a flag, an open field of a type that is not `Clone`, a choice of another type than the field's. What the mark alone
  shows to be wrong, `parse` without `like` among it, is a unit test of the derive.
- `flui-semantics`: a read between a change and its flush shows the form beside the label it belongs to; a bound that changed alone
  grows the revision with no call of the adapter, names the element in the delta, and an equal one does neither.
- `flui-widgets`: the table of §3; a refusal that runs no action and one that names several values; the field set and the others kept;
  a bound over a field of the same call; the action asked once for the made intent; a filled value out of its bounds offers nothing; a
  screen reader's request does the filled one. For a button: off with its action and with no rebuild from outside when the action
  tells, the form on its click, and press, key and click through one chain.
- `flui-driver`: a panic in `FromStr` is the answer and the next call is served; a redacting trace holds no value of a call, of a form
  and of a refusal; an exploration finds an action that fails at the greatest value, and shortens it to that argument.
  `flui-protocol`: a choice with a quote, a bar and a line break stays one choice of one line.
- `flui-widgets` reaches no reader of JSON with any feature, and its manifest forbids one (`reach-forbid`, a rule a reader of the change holds,
  ADR-0371). So neither an intent nor the code its derive makes can bring one into a binary; what an agent brings is ADR-0402's to hold.

## Pros and cons of the options

### 1. The operation's own intent, with open fields

- Good, because the button, the key, the screen reader and the agent keep one list, one label and one gate.
- Good, because the filled value is the default, so there is none to declare, and what the agent leaves out is what a person gets.
- Bad, because FLUI keeps a derive and a small vocabulary of kinds of its own.

### 2. Bounds answered by the action

- Good, because the action reads the state itself, so a bound is as fresh as the gate and no state is copied into the intent.
- Bad, because the bound stands away from the field it bounds, by a name the compiler cannot match, and an operation bound with a
  closure (`CallbackAction`) has no place for it.
- Bad, because the author keeps two answers in step, the bounds and the gate. What it gains, a second call before the frame of the
  first, the action refuses either way.

### 3. An element that holds the value and takes `set_value`

- Good, because it is there: a numeric range, its steps and its writes reach every screen reader and every agent.
- Bad, because it fits an element with one value it shows. A count beside a product, or a date with a reason, is no element's value.

### 4. A typed command for agents alone

- Good, because it needs no label and no filled value: the type is the tool.
- Bad, because an application then offers an agent what no person is offered, and the framework cannot tell.
- Bad, because it is a second offer on a node, with its own identity, gate, merge and binding, and each has to agree with the first.

### 5. `Deserialize` and `JsonSchema`

- Good, because authors know them and any type is an argument.
- Bad, because a JSON reader and a schema of each intent are linked into every application, which ADR-0402 exists to avoid.
- Bad, because the schema is open, so an exploration cannot make values of it, and serde stops at the first error.

### 6. A registry of tools

- Good, because WebMCP, Android's AppFunctions and `mcp_toolkit` do it, and an author knows it.
- Bad, because it is a second declaration that must answer again what hidden, covered, disabled, removed and stale mean.

### 7. A list of acts in one call

- Good, because it serves every application as it is and saves the calls between the steps.
- Bad, because the steps remain and may stop halfway. It is worth having beside this and does not depend on it.

## More information

- https://developer.chrome.com/docs/ai/webmcp/imperative-api, https://developer.chrome.com/docs/ai/webmcp/declarative-api,
  https://developer.chrome.com/docs/ai/webmcp/best-practices
- https://developer.android.com/ai/appfunctions/add-appfunctions
- https://developer.apple.com/videos/play/wwdc2026/345/, https://developer.apple.com/documentation/appintents
- https://docs.page/arenukvern/mcp_flutter/core/dynamic_tools_registry
- https://docs.rs/crate/gpui/0.2.0/source/src/action.rs

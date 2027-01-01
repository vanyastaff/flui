# ADR-0502: A handle a front end shows carries a mark of its run, drawn with the run and not counted

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Revised:** 2026-12-28 (§1: a dialog is a handle, [ADR-0558](ADR-0558-a-windows-dialog-is-a-question-its-development-client-may-answer-in-the-systems-place.md))
- **Revised:** 2026-12-24 (`Arguments::for_run`: `ErrorObject` is one pointer wide itself, so nothing returns it in a `Box`)
- **Supersedes:** [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  §5 only for the count of an app's runs and what is made of it: `RunTag` in the hello, in the launch
  values and in `ServiceConfig`, the form of a qualified handle (`2/w1/e12`), the qualifier of a
  hold's number, the first line of an outline, `Handles` and `parse_call`, the record `flui mcp` keeps
  of each tag's epoch, and the requests of `flui_driver`'s own connections, which name no epoch there;
  and the rule of its §4 and §7 that only a call that repeats is sent again, for a call another run of
  the app refused unlooked at (§3)
- **Related:** [ADR-0486](ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md)
  (the lines a handle stands in, and the reader who pays for them);
  [ADR-0238](ADR-0238-flui-driver-protocol.md) (the handles)

## Context and problem statement

An app numbers its windows and its elements from the start in every run. `e12` read before a restart
names something else after it, and `flui run` restarts the app at an edit it cannot reload, so a
model or a shell that keeps a handle taps whatever has its number now.

ADR-0421 §5 gives each run two names. The app draws one, its epoch, 32 random bits, and refuses a
request that names another. The supervisor counts the other, the run's tag, and hands it to each
process it starts; the front ends, `flui mcp` and `flui drive`, were to write it before every handle
they show.

A count tells apart only what one counter counted. These runs all have the tag `1`: the first of
every `flui run` session, an app started by hand, a page before and after a reload. A `flui mcp` that
keeps a record of the epochs it met tells some of them apart and hands out tags of its own, which
`flui drive` does not know. A server started anew under the same conversation has no record, and the
model on the other side still holds the handles.

How does a handle say which run it is of, to any reader, however it came by the handle?

## Decision drivers

- A handle of one run never reaches another, whoever keeps it, for however long, and whichever
  process reads it.
- No guess and no record: what tells two runs apart is what the app says of itself and what the
  handle says of itself.
- Losing the qualifier on the way, which a model or a person does, fails and never misdirects.
- What a model reads is short, and what it reads is what it writes back.
- The rule is one, for `flui mcp`, `flui drive` and whatever comes after them.

## Considered options

1. The counted tag, before every handle: `1/w1/e12`, `2/w1/e12` (ADR-0421 §5).
2. The counted tag behind the handle, and none for the first run: `w1/e12`, `w1/e12@2`.
3. A mark cut from the epoch behind every handle: `w1/e12@7f2m`.
4. A record in the adapter of the handles its client was sent.
5. The run as a parameter of its own in every call, said once at the head of an answer.
6. Handles no two runs share, minted by the app.

## Decision

Chosen option: 3.

### §1. The mark and the form

```rust
// flui_protocol::session
impl Epoch {
    /// The last four of the characters the epoch prints as: 20 of its 32 bits.
    pub fn mark(self) -> RunMark;
}
/// `w1/e12@7f2m`: the handle, and the mark of its run.
pub struct QualifiedHandle<H> { pub handle: H, pub run: RunMark }
impl<'a> QualifiedHandle<&'a str> {
    /// Reads what `Display` writes. A handle with no mark is `Unmarked`.
    pub fn read(text: &'a str) -> Result<Self, ReadQualifiedError>;
}
```

A window, an element and an element with its window take the mark in the same way, once, at the end.
No such handle and no mark holds an `@`, and no shell gives it a meaning. The run has one name, the
epoch, and the mark is a part of it: nothing counts runs, so the hello has no tag, a launch hands
over none, and a run that answers again has the marks it had.

A handle without a mark is refused, `invalid_argument`, before anything is connected. It is never read
as "the run that answers": that is the reading under which an old handle taps the wrong button.

An entry of the application's trail is a handle too, `t47` (`TrailEntryId`), and takes the mark. The
trail is the one journal that no window is named beside (`app.trail`, ADR-0496), and the lines an act
answers send their reader on in it: "3 more, since t47@7f2m".

The number of a recording or of a subscription takes no mark. Only the lease that made it finds it,
and a lease ends with its connection (ADR-0421 §1). Neither front end makes one: each is a stream,
which a model has no ear for.

The nodes of `inspect.*` (`v3.2`, `r12`, a layer's `l7:4.2`) are handles too, `InspectHandle`, and take
the mark: a node read before a restart names some other node after it. §2 holds for them as for a
window's elements.

A dialog of a window is a handle, `d3` (`DialogId`), and takes the mark: an answer to a question of a run that
ended would otherwise reach the first question of the next.

### §2. A call is made in the run its handles are of

```rust
// flui_driver::rows
impl Row {
    /// Takes the marks off the handles in `params` and checks what is left as the method's parameters.
    pub fn read(&self, params: Value) -> Result<Arguments, String>;
    /// Writes the mark of `run` behind each handle in `answer`.
    pub fn qualify(&self, answer: &mut Value, run: Option<RunMark>);
}
impl Arguments {
    /// The parameters as the app reads them; `stale` where another run answers.
    pub fn for_run(&self, run: Option<RunMark>) -> Result<Value, ErrorObject>;
}
pub fn qualify_refusal(refusal: &mut ErrorObject, run: RunMark);
```

- **The parameters cannot be had without the run.** `Arguments` gives them out for one run at a time,
  so no path to the app, the second try of a read included, sends a handle the run was not asked for.
- The places of the handles come from the protocol's schema (`WireSchema`), which the replay of a
  trace already walks, so a method or a field added to the protocol is covered with no line written
  for it. A text that looks like a handle is not one. Two texts hold one and are known by name: the
  line of the element that covers another, and what a refusal names.
- A call that names handles of two runs is `invalid_argument`. One whose run is not the one that
  answers is `stale`, retry `never`, with the handle as it was written, and nothing is sent. The
  refusal does not name the mark of the run that answers: a reader would write it behind the old
  handle.
- A call that names no handle goes to whichever run answers. That is how a reader that lost the app
  looks again: the app's only window needs no name, and `window.list` gives the marks of several. An
  act by a locator is such a call too. A locator is a description and not a memory: it is looked up in
  the tree the act finds, it must match one element there, and what it matches is acted on because it
  fits, as it is after a rebuild of the same run. The answer says when the app was replaced before it.
- A place that means nothing without its run names its `window`, whose handle says it: a place in a
  window's journal (`since`), which counts from the start of its run, and a point, of a target or of raw
  input, which was read off a picture or a rectangle of one run. Beside an element's handle, which says
  the run, `since` stands without it. A call that names such a place and no run is `invalid_argument`.
- What is read is written back and compared: parameters in a form in which the schema's places are not
  where the handles are (a structure written as an array) are refused, so no handle goes through with
  its mark unread.
- A refusal is an answer too: its subject and the elements it lists are written as an answer's are.
  Its message is the app's text and stays as it came.

### §3. Every request of the driver names its run

A connection of `flui_driver` puts the epoch of the hello it read on each request it sends, a Rust
test's included, and asks nothing before it has read one. The app compares it before it looks at the
method (ADR-0421 §5), so whatever stands between the two, a relay or a proxy that changed the app
behind it, a request reaches the run it was meant for or none. A caller has nothing to pass and
nothing to forget.

An app that answers `flui mcp` so has looked at nothing. The server closes the connection, dials
again, and sends the call to the run it finds, an act too, unless the call names a handle. A trace that
holds such a call says so of its failure (`another_run`), and the call is no step of the trace: the run
the trace is of never had it.

### Consequences

- Good, because a stale handle is refused by what it says of itself, in a server started a minute ago
  as in the one that showed it, and in both front ends alike.
- Good, because the run has one name. `flui run` counts nothing, no launch value carries a count, and
  the adapter keeps no record of what it showed or of the runs it met.
- Good, because a page reloaded in place is another run, and one whose connection broke is the same.
- Bad, because every handle is five characters longer, in an app that was never restarted too, and an
  outline is held to its budget with them.
- Bad, because two runs have one mark once in 2^20 pairs (about a million). A handle of the earlier
  one then passes, if it names something in the later one.
- Bad, because `e12` in the text of a refusal's message, which the app writes, has no mark. A model
  that copies it from there is refused, not misdirected.
- Bad, because a person who types `--window w1` is refused, and copies `w1@7f2m`. The app's only
  window needs no name.

### Confirmation

- `a_handle_of_a_replaced_run_is_refused_on_every_later_call`,
  `a_server_refuses_a_handle_of_a_run_it_never_met`,
  `the_handles_of_a_run_that_answers_again_are_good_again`,
  `a_call_is_not_sent_into_an_app_that_replaced_the_one_it_was_made_for` and
  `a_read_that_goes_again_is_still_meant_for_its_run` hold §2 for `flui mcp`,
  `a_handle_one_command_printed_is_refused_once_the_app_is_replaced` and
  `a_call_that_does_not_say_which_run_it_is_of_is_refused_unsent` for `flui drive`, and
  `a_window_of_another_run_is_not_recorded` for `flui record`.
- `every_handle_of_an_answer_names_its_run` and `an_element_a_refusal_names_can_be_acted_on` hold
  what is written, `a_call_is_meant_for_one_run` what is read, and
  `a_handle_names_its_run_in_five_characters_and_reads_back` the form.
- `flui_driver::testing::ScriptedAgent` answers no request that does not name its run, so every test
  over it holds §3; `a_call_goes_again_to_the_run_that_stands_behind_a_relay` and
  `a_run_that_refuses_twice_is_not_asked_again` hold what the server does with the app's own refusal,
  and `a_call_another_run_refused_is_a_step_of_the_run_that_made_it` what a trace makes of it.

## Pros and cons of the options

### 1. The counted tag, before every handle

- Good, because it is short, and a reader sees which run is the later one.
- Bad, because runs of different counters share a tag, and those are the common ones: two sessions of
  `flui run`, an app started by hand twice, a page reloaded.
- Bad, because the tag needs a way from the supervisor into each kind of app, a launch variable, an
  intent's extra and a page's property, and an end when the count runs out.

### 2. The counted tag behind the handle, none for the first run

- Good, because an app that was never restarted costs its reader nothing.
- Bad, as option 1, and worse: a handle without a tag is good in the first run of every counter, so
  the collision needs no restart at all. `e12` from yesterday's session passes in today's.
- Bad, because leaving the tag out is a spelling of the first run and not a mistake.

### 3. A mark cut from the epoch

- Good, because the app draws it, however the app was started and whoever reads it.
- Good, because it needs nothing the hello does not already carry.
- Bad, because the reader pays five characters in every line.

Four characters are a choice between that price and chance: three would let one replaced run in 32 768
pass. All seven would let a front end hand the reader's epoch to the app, which then checks it itself.
The front end compares the mark with the hello it read and every request names that hello's run (§3),
so nothing reaches a run the front end did not compare: the three characters more, on every line, buy
only the one pair of runs in a million, and that only for a handle both gave out.

### 4. A record of what the client was sent

- Good, because the handles stay as the app writes them.
- Bad, because it answers "was this shown?" for the question "which run is it of?". It needs a rule
  for each way the two differ: a cut line, a cancelled call, a call asked beside the read.
- Bad, because it works for one front end that lives on. A command line has no memory, and a server
  started anew has lost it.

### 5. The run beside the call

- Good, because an answer says it once.
- Bad, because every tool has one more parameter, which a model leaves out or copies from the newest
  answer, and then the old handle means what it did before.

### 6. Handles no two runs share

- Good, because the app refuses an old handle by itself, and a Rust test's handles too.
- Bad, because a test that drives the app in process, and every trace and golden, pays for a run that
  cannot change under it.
- Bad, because the handle on the wire is then longer than the one shown, or both carry the mark: the
  reader's price is the same, and the protocol's is added.

## More information

Playwright MCP's references are valid within one snapshot and until the page changes, and an old one
is answered with "not found in the current page snapshot" (<https://playwright.dev/mcp/snapshots>,
read on 2026-12-23): a reader there takes a new snapshot after each change. FLUI's elements keep
their handles for as long as they live (ADR-0238 §4), so only a restart makes one old, and nothing
but its run tells.

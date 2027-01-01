# ADR-0558: A window's dialog is a question its development client may answer in the system's place

- **Status:** Accepted (2026-12-28); implemented but for what [gaps](../gaps.md) lists under ADR-0558
- **Date:** 2026-12-28
- **Related:** [ADR-0154](ADR-0154-capability-crates.md) (the dialogs and their providers);
  [ADR-0344](ADR-0344-a-dialog-lasts-while-its-caller-holds-it-and-ends-with-its-window.md) (what ends a dialog, which stands);
  [ADR-0151](ADR-0151-platform-layer-boundary-and-names.md) §16 (a driven app's providers: its sentence that the driver substitutes them through `scripted` is what this record gives another form);
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md) (which binaries hold an agent);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (state is committed before user code);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) (how a row is named);
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) (leases, holds, authorities)

## Context and problem statement

An application that opens a file dialog or a message box waits for the operating system's window. A
development client (`flui drive`, `flui mcp`, a test over a connection) sees none of it: the tree does
not change, no event comes, and the client is not told why its press did nothing. It cannot answer
either. On Windows the `os` lane may reach the dialog through the accessibility API; the Wayland lane,
the iOS Simulator lane and a page's file picker have no such way.

What the client does meanwhile is wrong too. The system keeps the person from a window under its
dialog; an injected press goes to the runtime past that, so a test passes on a press nobody could make.

Only a test that builds its own host scripts an answer, by registering `ScriptedSystem` in place of
`SystemPlugin` (`a_dialog_a_tap_through_the_agent_opens_is_answered_by_the_script`).

Others answer this so:

| Who | How | What the client does not get |
|---|---|---|
| Chrome's DevTools protocol, and Playwright over it (`Page.setInterceptFileChooserDialog`, `filechooser`) | the browser asks the client in place of the dialog | the title and the filters: `FileChooser` says only `isMultiple` and the element |
| WebDriver BiDi (`input.fileDialogOpened`, `input.setFiles`) | an event names the element and `multiple` | the same |
| Electron with Playwright (`electron-playwright-helpers`) | a stub replaces `dialog.showOpenDialog` with a value set before the call | the question: the value is given blind, one for each method, and the originals come back only where the application stored them |
| Patrol, for Flutter | the system's own dialog through UI Automator or XCTest | the desktop, and a selector that holds between versions of the system |

Scope: the dialogs of `flui-system` (`FileDialogs`, `MessageBoxes`), a contract type in
`flui-platform`, the agent side of `UiRuntime`, and rows of `flui-protocol`. How does a client that
drives a window see and answer the question the window asks a person?

## Decision drivers

- One owner of a window's open question: the table of one dialog a window (`OpenDialogs`), not a second
  record beside it.
- Accepted work is delivered: a question whose client goes is asked of the person, never lost and never
  answered on their behalf.
- What the person answered stands: an answer the system gave before the client's is the caller's.
- A person who works beside an agent keeps the system's dialogs unless the agent took them.
- The client answers what was asked: it reads the title, the filters, the buttons and the limits first.
- An answer is held to the same rule as the system's. A client learns of a wrong one and may answer again.
- A path named to an application is a file the application reads or writes: a model names one only where the
  person allowed it.
- A binary with no agent hook answers nothing.

Targets:

| Target | Bar | Held by |
|---|---|---|
| Times one question is shown by the system | at most once | `a_question_is_put_to_the_system_once` |
| What a lease's end leaves | the unanswered question on the system's screen, in the same owner turn; behind a reply sent before, once that is refused or its look at a path begins | `a_lease_that_ends_hands_its_question_to_the_system`, `a_question_whose_last_reply_is_refused_is_the_systems`, `a_question_does_not_wait_for_a_look_whose_client_went` |
| Answers a caller hears | one: the first resolved, a provider's or the client's | `the_first_answer_of_two_is_the_callers` |
| Bytes one answer carries | 512 KiB in all; the request's own `max_bytes` where that is less | `an_answer_past_its_bytes_is_refused_and_the_question_stays`, `a_reply_the_question_cannot_have_leaves_it_open` |

## Considered options

1. Answers scripted before the call, as Electron's helpers do.
2. The system's own dialog driven through the `os` lane.
3. The driver turns on `flui-platform/scripted` and substitutes the provider (ADR-0151 §16).
4. The open question is state of the window that a client reads and answers. Whether the system shows it as
   well is a hold of the client (chosen).
5. As 4, with the dialogs taken by any driver's connection, as Playwright does for JavaScript dialogs.
6. As 4, and a client takes a question back from the system and hands it over again as often as it likes.

## Decision

Chosen: 4.

### §1. A question lives where the window's one dialog lives

`OpenDialogs` keeps for each open dialog its request, its number and the caller's resolver, and it is the one
table of them. `flui_platform::capability::questions` holds what a runtime needs to reach it, as owner-thread
state in the runtime's slots, with no type of the protocol:

```rust
/// What a window asks a person, in the words the system would show.
#[non_exhaustive]
pub enum Question { Open(OpenQuestion), Save(SaveQuestion), Message(MessageQuestion) }

/// A capability's open questions: read where they are kept, never copied out.
pub trait Asks: 'static {
    fn open_in(&self, window: WindowId) -> Option<PendingQuestion>;   // number, question, whether the system shows it
    fn number_in(&self, window: WindowId) -> Option<QuestionNumber>;   // without reading it
    /// Answers the question, in the order answers arrive: `heard` is resolved once the reply was taken or refused,
    /// at a later owner turn. A reply the question cannot have changes nothing.
    fn answer(&self, window: WindowId, number: QuestionNumber, reply: Reply,
        heard: Resolver<Result<ReplyOutcome, ReplyRefused>>);
    /// Shows a question the system does not show yet; where the system shows one only from a person's gesture,
    /// ends it `unavailable` instead.
    fn show(&self, window: WindowId);
}

/// A client's side, which the runtime installs as it vends its first agent window (ADR-0402 §1).
pub trait Client: 'static {
    /// Whether the client answers this window's questions, so that the system is not asked.
    fn answers(&self, window: WindowId) -> bool;
    /// A question was asked, or ended. Called with nothing of the table borrowed.
    fn changed(&self, window: WindowId, change: QuestionChange);
}
```

- **The system is asked at most once.** `OpenDialogs::show` calls the backend unless a client answers the
  window. A question held back so is shown by `Asks::show` when the client goes.
- **An open question may be answered where the system shows it too**: a client that finds the application
  waiting answers what is on screen. The answer ends the dialog as a provider's does, so its `DialogHold` is
  dropped, which dismisses it (ADR-0344 §2). A provider whose dialog cannot be dismissed says so in the hold
  (`DialogHold::standing`: a page's file picker, above all), and its question is the person's alone: the
  client is refused `not_supported`, since the picker would stay over the page and every later dialog be `Busy`.
- **The first answer is the caller's.** A client's reply travels as a provider's answer does, through a
  `Resolver` of the owner's `CompletionSource`, and the owner settles the two in the order they were resolved.
  A pick resolved first ends the question, and the client's reply finds it ended and is refused `gone`. What a provider
  still reads after the person accepted (Android copies the picks of an open) is not resolved yet, and there the
  client's answer is first. What it still writes is: a save the person placed is written whoever waits, so the hold
  says that they chose (`DialogHold::answered_once`), and the question is theirs from then on.
- **A reply on its way is an answer.** `Asks::show` leaves a question alone until the replies sent before it had their
  turn, so a client that answers and goes has answered. A reply that is refused puts the question to the system, if no
  client is left. A look at a path is not waited for: on a stalled volume it may never end, so the question is the
  system's while it runs, and what it finds is one more answer of which the first is the caller's.
- **The answer rule is one.** A reply is converted and run through the check `show` was given
  (`OpenAnswerRule`, a save's filter, a box's buttons) before the caller's resolver is taken. For a provider
  the same check's failure is the caller's error, as before.
- **No borrow is held** while a backend shows, a hold drops, a resolver resolves or `changed` runs. A backend
  that panics as `Asks::show` calls it ends the question, and the caller's completion ends `ProviderDropped`.

### §2. Rows

A read of the window, and a group `dialog`, an instrument that keeps state a call leaves in the app. All are
of the tier `control`; the refusal of §3 names `window.dialog`, so a model that needs them learns of them.

| Row | Effect | Leaves | Does |
|---|---|---|---|
| `window.dialog` | read only | nothing | the open question, if any: its handle, its kind, whether the system shows it, and all the request says |
| `dialog.set_answerer` | acting | touches `dialog` | `client`: the system is not asked this window's next questions. `system`: it is, and an open one held back is shown now, unless a reply to it is on its way |
| `dialog.answer` | acting | nothing | answers the question named: files by their contents, a button, or `cancelled` |
| `dialog.answer_path` | acting | nothing, needs `files` | answers it with paths on the application's machine |

- A dialog is a handle, `DialogId`, `d3` on the wire and `d3@7f2m` where a front end shows it (ADR-0502): the numbers
  start anew in each run, and a plain number would let an answer to a question of a run that ended reach the first
  question of the next. A replay of a trace pairs it as it pairs a window.
- `Hold` gains `dialog`, a field of `DriverHolds`: an observer cannot hold it, and `Client::answers` reads the
  lease table, so there is no flag beside it. `set_answerer` is `Sets`.
- `Authority` gains `files`. A column of the row holds it, as it holds `launch` and `attach`: `flui mcp` lists the row
  only under `--allow files`, and a session it was not granted to refuses the call before it is sent (ADR-0421 §9).
  `flui drive` holds it, since a person typed the path.
- The events `window.dialog_opened` and `window.dialog_closed` carry the handle, the second while the window that closes still has readers. A wait has a condition on the
  state, `{"dialog": true}` or `false`, read as the wait arrives, so a question asked before it is not missed. A
  wait for `false` awaits a person, so it is never cut short as idle.
- `Hold`, `Authority` and `EventName` are closed unions: this is a breaking version of the protocol
  (ADR-0342). A question's kind is open, so a later kind is not.
- `prompt`, WebDriver's word, is taken by JavaScript's; Chrome's protocol and Playwright say `dialog` for both
  kinds, and so does `flui-system`.

### §3. A window under a dialog refuses other acts

While a question is open, whoever answers it, a row that sends input or performs an action is refused at once:
`not_actionable`, the failed check `unblocked`, retry `never`, the dialog as the handle and the message naming
`window.dialog`. An act held for its target, and input whose turn has not come, are answered so as the question
opens. Input that has begun plays to its end, so that what it pressed comes up; the release of input already
held passes. `wait.settled` does not wait for a question: a window that asks is at rest.

The system keeps a person from a window under its dialog; the rule gives an agent's injected input the same
answer. A person's own press, and one of the `os` lane, is not refused where no system's dialog is shown: it
is real input, and a second dialog it opens is `Busy`, as it is for any window that shows one.

### §4. Files by their contents, or by a path the person allows

`dialog.answer` gives a file as a name and its bytes in base64, and a folder as a name and such files, each at a
relative path: the forms a browser's and iOS's picks have (`PickedForm::Contents`, `PickedForm::Folder`), so
they name nothing on the machine. A line of the protocol is at most 1 MiB (`flui_protocol::framing`), which bounds
the bytes: the client checks an answer's before it sends one, since a longer line ends the conversation. A larger
file is given by a path; for a page there is no way yet (`docs/gaps.md`). What `window.dialog` answers is bounded too:
text past 64 KiB is left out and counted, and a save's contents are a length.

A save whose request carries its contents is answered by a `name`. The application hears the form a browser
gives (`PickedForm::Contents`, whose text then says that the bytes were taken, not where), nothing is written, and the row answers the length and the
SHA-256 of what would have been. Contents past 256 KiB are digested off the owner thread, eight at a time where the
target has threads; a ninth, and a page's, on the owner thread. A save whose request carries none asks for a place the application writes, and
takes `dialog.answer_path` alone.

`dialog.answer_path` takes absolute paths. For an open, each is judged off the owner thread by what it names: a
regular file or a folder, as the request asks, and anything else is refused with the question left open. The
application opens it itself, and checks what it opened as it does for a person's pick.
For a save the folder has to exist. The judging takes one of the runtime's off-owner places and refuses `busy` with none
free; the number is read again when it returns, and a question that ended meanwhile, with its window or by a person,
answers the row `gone`. A lease that ends after the reply was sent does not take it back.
A page has no paths and refuses the row `not_supported`.

An exploration (`app.explore`) takes no step under a dialog and does not answer one: its steps end there, as where the
application is left, and it starts the application again for others.

A trace keeps the question and the reply as it keeps any text of the application. Of a file's bytes it keeps the
length and the digest, whether or not it keeps text, and nothing of an answer that does not read as one. The refusal of
such an answer quotes it, so the message of a `dialog.answer` refused `invalid_argument` is left out too. A replay
stops at a step that gave files, and at one that named paths: they were chosen for another run.

### §5. The end of the hold

A lease's end by its holder clears the hold with the lease and shows the question held back, in the same owner
turn, after the window's own state is committed and contained like every release (ADR-0421 §2). At a window's
close and at the runtime's drop the dialog ends first, as it does today, and nothing is shown. What a reply sent before
the lease ended changes stands in §1.

A browser opens a file picker only from a person's gesture, and saves without one as a download nobody chose. So on a
page a question held back ends `unavailable` in place of being shown (`FileDialogBackend::needs_gesture`).

### Consequences

- Good, because a client that finds the application waiting reads why and answers the dialog on screen.
- Good, because one path serves every platform, the headless host included, and no question is asked twice.
- Bad, because the system's dialog is not tested while a client answers. The `os` lane remains for that.
- Bad, because the conversion of a reply is linked wherever dialogs are, though nothing reaches it without a
  hook: it is a match over plain data.
- Neutral, because sharing, opening a link and asking for a permission are not questions yet; each joins
  `Question` with its capability.

### Confirmation

- `flui-system`, over `testing::ScriptedSystem` and a client in the slot: the targets' tests;
  `a_reply_the_question_cannot_have_leaves_it_open`; `a_window_that_closes_ends_a_question_held_back`;
  `a_backend_that_panics_as_a_question_is_handed_over_ends_it`; `a_dialog_opened_as_another_is_answered_is_the_next_question`.
- The runtime's side, in `flui-system` over the headless host: `an_act_under_a_dialog_is_refused_at_once`;
  `an_act_held_for_its_target_ends_as_a_dialog_opens`; `an_observer_reads_a_question_and_cannot_answer`; in
  `flui-runtime` the table test of what a handler leaves (ADR-0421 §3).
- `flui-driver`: `a_path_needs_the_files_authority`; `a_file_a_dialog_was_given_is_kept_by_its_digest`;
  `a_dialog_over_the_window_ends_the_steps`. An application driven over X11 and one in Chrome have not taken a file yet.

## Pros and cons of the options

### 1. Answers scripted before the call

- Good, because it needs no state in the window.
- Bad, because the client answers blind, and an answer nothing asked for waits for the wrong dialog.

### 2. The system's own dialog through the `os` lane

- Good, because the dialog itself is tested.
- Bad, because three lanes cannot reach it, and each system, version and language has another tree.

### 3. The scripted provider, turned on by the driver

- Good, because it exists.
- Bad, because the provider is chosen as the application is composed: a client that connects later has the
  system's, and a person beside a scripted application has none.

### 4. The open question as state of the window

- Good, because one table owns it and every ending is the dialog's own.
- Bad, because a dialog keeps its request until it is answered.

### 5. Taken by any driver's connection

- Good, because a client never meets a system's dialog.
- Bad, because a person who works beside an agent loses their dialogs without anyone asking for it.

### 6. Taken back and handed over at will

- Good, because a client hides a dialog that is already on screen without answering it.
- Bad, because a page cannot close its picker and shows no second one, so a question handed over twice is lost; and a
  person's pick that is on its way as the client takes the question is dropped.

## More information

- Playwright, `FileChooser`: <https://playwright.dev/docs/api/class-filechooser>
- MDN, `input.fileDialogOpened`: <https://developer.mozilla.org/en-US/docs/Web/WebDriver/Reference/BiDi/Modules/input/fileDialogOpened>
- `electron-playwright-helpers` 2.1.0, README: <https://app.unpkg.com/electron-playwright-helpers@2.1.0/files/README.md>

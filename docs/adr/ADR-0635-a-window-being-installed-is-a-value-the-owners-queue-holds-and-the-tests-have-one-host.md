# ADR-0635: A window being installed is a value the owner's queue holds, and the tests have one host

- **Status:** Implemented (2027-01-01)
- **Date:** 2026-12-31
- **Related:** [ADR-0258](ADR-0258-owner-turn-panic-boundary-and-terminal-exit.md) (what a failed work item leaves behind),
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (what becomes of a failure already contained),
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (no borrow is held while a host call runs),
  [ADR-0507](ADR-0507-a-runtime-without-frames-is-served-by-the-owners-turn.md) (the turn without a frame)

## Context and problem statement

`OwnerHost` runs accepted work in order and calls the native host through `&dyn OwnerEffects`, a trait of 15 methods,
four of them with a default body. One host implements it in production (`HostState` of `flui-app`). The tests of
`flui-runtime` implement it 28 times in 15 files. What those 28 say, read at `cbab31872`; two of them only pass calls on to
another:

| Methods | Fixtures with a body of their own |
|---|---|
| `frame` | 22 |
| `request_continuation` | 19 answer, 7 panic |
| `after_turn` | 7 |
| `retire_presentation`, `text_sizing` | 3 each |
| `commit_install` | 3; 23 panic, because the trait makes them answer |
| `finish_install`, `cancel_install` | 1 each; 22 panic in the second |
| `resize_surface` | 2 |
| `retire_host`, `frame_rate_demand_changed` | 1 each |
| `runtime_lifecycle`, `runtimes_stopped` | none |

Two defects stand behind the numbers. A new required method edits 15 test files, so four methods got a default body
instead, and a default is an answer production may never have been asked for. And the installation of a window is the one
kind of work whose state the owner does not hold: the queue carries an `InstallToken`, the host keeps the bundle in a
list, and finds it by address in `commit_install`, `cancel_install` and `finish_install`, each with an
`expect("BUG: …")` for the case that the two disagree.

What is the contract between the owner and its host, so that a test states only the work it is about and the compiler still
makes the production host answer everything?

## Decision drivers

- A test of one kind of work names only that kind; a new kind changes the production host and one file for tests.
- The order of host calls, and which failure wins, are part of the contract and stay as the tests of today hold them.
- A host call runs with no borrow of the owner's state held, and may call the owner again.
- No allocation is added to a frame, and no lookup that can miss where ownership can say the same.

## Considered options

1. One scripted host in `flui_runtime::testing`; the trait as it is.
2. A trait for each role (installation, life of the host, frame and surface), taken together by the owner.
3. Effects as values: the owner returns what is to be done, the host does it and answers with a token.
4. The installation as a value the queue owns, and one scripted host for what is left.

## Decision

Option 4.

**§1. The queue owns an installation.** `queue_install` takes the prepared proposal and the native half, and the owner
hands both to the step whose turn comes:

```rust
/// The native half of a window that waits for its installation.
pub trait NativeInstall {
    /// Publish both halves, with no runtime checked out. `None` if the installation is refused.
    fn commit(self: Box<Self>, prepared: PreparedInstall, recovery: RecoveryState) -> Option<CommittedInstall>;
    /// The host closed first. Reaches nothing of the host.
    fn cancel(self: Box<Self>, prepared: PreparedInstall, recovery: RecoveryState);
}

pub struct CommittedInstall {
    pub initial: InstallInitialization,
    pub receipt: Box<dyn InstallReceipt>,
}

/// What is still owed to an installation that is published and not yet initialized.
pub trait InstallReceipt {
    fn finish(self: Box<Self>, outcome: InitializationOutcome, recovery: RecoveryState);
}

impl OwnerHost {
    pub fn queue_install(
        &self,
        prepared: PreparedInstall,
        native: Box<dyn NativeInstall>,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, RefusedQueuedInstall>;
}

/// An installation that did not join the queue. `Debug` is written by hand and prints the error.
pub struct RefusedQueuedInstall {
    pub error: PublicationError,
    pub prepared: PreparedInstall,
    pub native: Box<dyn NativeInstall>,
}
```

- **Once and in order, by type.** `self: Box<Self>` lets a step happen at most once, a cancelled installation has no
  receipt, and a receipt exists only after the commit. `commit_install`, `finish_install` and `cancel_install` leave
  `OwnerEffects`. `InstallToken`, `RefusedInstallToken` and `PreparedInstall::take_delivery` are deleted; the authorizer
  that admission checks is the one `PreparedInstall` holds. `HostState` loses its two lists and their lookups.
- **Answered on every path.** A box can be dropped instead of used: by an unwind out of `commit`, or by an owner dropped
  with work in its queue. So the half, and after it the receipt, holds the one value that answers the `Installation`, and
  that value answers `InitializationFailed` when it is dropped unused. A caller never waits for an installation nobody holds.
- **Retired inside the owner's containment.** `cancel` answers, then drops the proposal, the native bundle and the window,
  in that order. The destructors are user code, so the whole call is contained, no borrow is held, and the next
  installation is cancelled whatever the first one did.
- **The host is reached by `Weak`.** The host owns the owner and the owner its queue, so a strong reference from the queue
  would keep a closed host alive. `commit` and `finish` run inside a turn the host drives, where it upgrades. `cancel` may
  run while the host is being dropped, and uses nothing of it.
- **Which windows are being installed** is still asked by the exit policy (`has_pending_installs`) and by the routing of
  URLs (`open_target`). They read a list of its own `Rc` that holds each window weakly. Its entry is a guard in the half and
  then in the receipt; it is withdrawn, and the borrow of the list released, before the window is discarded: at the start of
  `cancel`, of `finish` and of a refusal in `commit`, and first of all fields where the value is only dropped. A window
  that closes while it is still listed would be told that the application may not exit, and nothing would ask again.

**§2. `OwnerEffects` has no default body.** `background`, `text_sizing`, `tracks_frame_rate_demand` and
`frame_rate_demand_changed` become required, so that a new kind of work does not compile until `HostState` answers it.

**§3. One host for tests,** `flui_runtime::testing::ScriptedHost`, behind the feature `testing`. It implements every
method, records each call as a `HostCall` and runs the closure given for it:

```rust
let host = ScriptedHost::new()
    .on_frame(|host, address, runtime| { /* `host` is what reentrant work is delivered with */ })
    .after_turn(|host, recovery| {})
    .refusing_continuations();
frames.deliver(VSYNC, &host)?;
assert_eq!(host.calls(), [HostCall::Frame(address), HostCall::AfterTurn(RecoveryState::Healthy)]);
```

- Without a closure a call is recorded and answered as by a host that has no work of its own: a turn without a frame runs
  `UiRuntime::pump_background`, a frontier is returned, a continuation is accepted, and demand for the refresh rate is not
  tracked. `tracks_frame_rate_demand` is asked after each work item and is a setting of the host, so it is not recorded.
- A call is recorded before its closure runs, with no borrow of the record held, so a call that panics is in the record
  and a closure may reach the host again. Closures are `Fn`: one that runs inside itself would find an `FnMut` borrowed.
  Where a test asks what came before a call returned, its closure writes a mark into the same record
  (`host.mark("frame returned")`).
- That something did not happen is read from the record. No default of the host panics: inside a turn the owner contains
  a panic, and it could be taken for the failure the test is about.

`ScriptedInstall`, beside it, is the native half and the receipt for tests. It is made by `host.install()`, writes
`HostCall::Commit`, `CommitRefused`, `Finish` and `Cancel` into the record of that host, and its closures take the host, so a test can shut
the owner down or queue another installation from inside each step.

No other implementation of the three traits stands in a test of `flui-runtime`.

### Three tests under each option

Lines of the double alone, for the tests the contract was tried on. Options 1 and 4 read the same in a test that installs
nothing; they part where one does.

| Test | Today | 1 and 4: scripted host | 2: roles | 3: values |
|---|---|---|---|---|
| `frame_rate_demand`: a hook that panics is offered the edge again | 5 fields, 13 methods, 8 of them empty or panicking | `.tracking_frame_rate_demand()` and a closure that fails once; the record holds the edge twice | its role has 2 methods; `deliver` still wants the other roles | the test returns "failed" for the edge; that a real hook's panic is caught is no longer what it tests |
| `owner_close`: a close fences new work and keeps earlier frames | 9 fields, 11 methods, 8 of them with nothing to say | `.on_frame`, `.on_retire_presentation`, `.after_turn` over clones of the dispatchers | three roles, each with a part of one trace | the work accepted inside a frame has no frame to be inside of: the test drives the loop itself |
| `owner_delivery`: a proposal survives the checkout and is published after it | 3 fields, 11 methods, 9 of them with nothing to say | `.on_frame` and `.after_turn` over one shared cell | two roles over one shared cell | the lease is in the test's hands, so that it is active is the test's own doing |

What each does with the three orders that are easy to get wrong:

| Order | 1 and 2 | 3 | 4 |
|---|---|---|---|
| a host call panics inside the turn | contained by the owner | reported by the host, if it does | as 1, and an installation answers when dropped |
| a host call reaches the owner again | the same `effects` is passed on | two loops over one state | as 1 |
| a host of another incarnation | told by address, or by the lookup that fails | a token to compare | a half holds the host it was made for |

### Consequences

- Good, because a new kind of work is a method of the trait, its answer in `HostState` and one in `ScriptedHost`.
- Good, because an installation cannot be committed twice or finished before its commit, and one that is lost answers.
- Good, because production is asked about every kind of work by the compiler.
- Neutral, because a window's installation makes two more allocations, and a frame none.
- Bad, because the trait stays one of twelve methods: a test can still script work it is not about.
- Bad, because a closure of a test holds clones of what it uses where a type of its own had fields.

The records of the old shape moved with it: the frame-rate paragraph of
`crates/flui-runtime/ARCHITECTURE.md`, the loans of opened URLs in `crates/flui-app/ARCHITECTURE.md` and the entry of
`docs/gaps.md` on an installation's end.

### Confirmation

- The compiler: the moves of §1, the missing default bodies of §2.
- `git grep 'OwnerEffects for'` names `HostState`, `ScriptedHost` and nothing else.
- The tests under `crates/flui-runtime/tests/contracts/` keep their expected order of calls and their names, but for the
  refusal of a foreign owner, which returns two halves in place of a token. The rows of `owner_registry` are tests of their own.
- New tests in `owner_registry`: an installation whose `commit` panics, and one dropped with its owner, leave nobody to keep their
  half; a proposal whose destructor panics does not stop the next installation from being cancelled; the owner is shut
  down from `commit` and from `finish`; `commit` queues another installation; a proposal of another owner is refused with
  both halves returned.
- New tests in `flui-app`: the last window, refused before it was published, lets the application exit; a host dropped
  with an installation in its queue answers it; a half or a receipt dropped with no step run answers too.
- The count of allocations in a frame (`cargo test -p flui --test perf`) does not change.

## Pros and cons of the options

### 1. One scripted host, the trait as it is

- Good, because production does not change.
- Bad, because the scripted host needs a default for an installation nobody queued, which can only panic or invent one.
- Bad, because the host still finds by address what it was given by value.

### 2. A trait for each role

- Good, because a fixture would implement the role it is about.
- Bad, because one delivery takes all of them: the queue mixes kinds of work, and `deliver` of a frame may run a close, a
  lifecycle change and an installation that were accepted before it. Each call passes every role, and each test still
  supplies them.
- Bad, because the table above has no clean cut: frames, retirement, the end of a turn and continuation meet in the same
  fixtures.

### 3. Effects as values

- Good, because a test compares data and needs no double, as in protocol cores written without input and output
  ([sans-io](https://sans-io.readthedocs.io/)).
- Bad, because `frame` takes `&mut UiRuntime` while the owner has it checked out: as a value the effect would carry the
  checked-out runtime to the host and back, and a host that loses it loses the runtime.
- Bad, because the owner contains a panic of each call and decides by it what runs next. A host that runs the effects
  would have to report each failure back, and forgetting to would compile.
- Bad, because a modal loop of the system reenters the owner from inside a native call, so the host would drive the same
  state from two places at once.

### 4. The installation as a value, and one scripted host

- Good, because it takes from option 3 what fits: the one kind of work whose state can travel is a value.
- Good, because nothing is left in the trait that a host without work cannot answer.
- Bad, because `HostState` changes how it holds a window under installation.

## More information

Revisit when a second production host appears, or when a kind of work joins that only some hosts have: that is the case
roles are for.

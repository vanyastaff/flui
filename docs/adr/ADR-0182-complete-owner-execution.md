# ADR-0182: The UI owner executes complete scheduler turns

- **Status:** Accepted (2026-10-10)
- **Date:** 2026-10-10
- **Revised:** 2027-01-01: Verification names `tests/owner_callbacks.rs`, `tests/owner_background.rs`, `tests/owner_retirement_custody.rs` and `ui_runtime::tests` directly.
- **Supersedes:** ADR-0136's scheduler frame-entry API and ADR-0083's raw background execution sequence; ADR-0175's statement that scheduler frame entry points accept an owner argument.
- **Superseded-by:** [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md),
  only where cleanup retains the produced frame result, refused envelopes and wakers after a
  failure, and the paragraph calling ADR-0127's exceptional retention deliberate leakage: they
  are destroyed under the turn's containment.
- **Superseded-by:** [ADR-0368](ADR-0368-a-frame-polls-its-tasks-runs-its-pipeline-then-its-post-frame-callbacks.md) for "before transient callbacks" only: preparation runs before the frame's tasks are polled.
- **Related:** [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md), [ADR-0127](ADR-0127-exceptional-path-retention.md), [ADR-0175](ADR-0175-owner-local-scheduling-and-animation.md), [ADR-0178](ADR-0178-notification-first-failure-custody.md).

## Decision

`UpdateScheduler` is the producer and observation handle. Only `OwnerFrame`
executes a complete frame or background turn. Its private admission permit is
acquired before diagnostics, demand consumption or runtime preparation, and
remains active through completion delivery, callable retirement and temporary
scheduler release. Recursive, retired and closed execution return typed
refusals before invoking the submitted work. Retirement is permanent for that
owner; a replacement owns fresh task and post-frame storage.

A frame accepts an Idle preparation callable and a persistent pipeline callable.
The owner invokes both by borrowing their owned envelopes, once each. The
runtime prepares timestamp, owner commands, geometry and text-commit exclusion
inside admission, before transient callbacks. A background turn consumes old
demand, prepares geometry, then polls one ready batch without visual phases.
Failed preparation skips polling and preserves ready work; bounded existing
wake recovery repairs delivery debt when the host survives containment.

The owner holds a produced frame result outside later invocation catches.
Cleanup retains it after a failure, instead of running arbitrary result
destructors while unwinding. Preparation and pipeline callable envelopes retire
separately; dropping a tuple of two hostile envelopes could abort before the
boundary sees a failure. This does not extend borrowed invocation to consumed
`FnOnce` transient or post-frame callbacks.
The same custody covers refused envelopes, completion wakers, diagnostics,
recovery hooks and owner retirement. A live owner-local failure signal protects
reentrant cleanup even when user code has caught a nested panic and
`thread::panicking()` is false. It carries no payload and grants no execution
authority; the enclosing boundary retains the first payload. During admitted
execution, producer-side callback removal, hook replacement and task retirement
consult that same live signal before releasing an opaque envelope. The binding
is weak and scoped to the turn, so it neither extends owner lifetime nor changes
healthy destruction after the turn ends. Wake delivery upgrades a metadata-only
atomic receipt before invoking a hook and reads it again before retirement.
A worker can finish after the owner turn ends: its failed receipt remains
authoritative for that delivery. Completion withdraws weak publication before
resetting exclusively owned current custody or detaching it into a fresh receipt
if any strong or weak observer still holds the earlier one. A later worker
failure cannot contaminate a new healthy refusal or admission. Exclusively owned
receipts are reused; receipt ownership grants no UI authority.

Standalone refused-envelope retirement and explicit owner retirement establish
the same outermost custody lifetime. Presentation capture retirement uses that
same implementation through weak owner-local cleanup metadata (ADR-0183); it
cannot retain the scheduler or task queues, and nested owner execution is refused
until retirement and temporary scheduler release finish. Cleanup publishes the
receipt before releasing
captures, retain any upgraded temporary scheduler through terminal release, and
withdraw publication before ending caller custody. Recursive cleanup borrows
the enclosing scope; catching a nested failure cannot clear it. A later healthy
refusal starts independently, even after an earlier cleanup returned a failure
payload or completed with a failure caught by user code.
Task-store and post-frame-lane custody are published even after scheduler weak authority closes;
closed execution retires submitted envelopes under that same publication.
The receipt protects surviving task envelopes and rejected post-frame captures
without reviving the scheduler. A healthy rejection still retires its callback
normally; a missing lane has no surviving owner custody and follows ordinary
unwind retention.

Temporary scheduler release distinguishes an ordinary reference release from
the actual last strong release. Actual destruction closes weak upgrades before
completion delivery and capture retirement, and detaches every opaque queue
before invoking user code. A terminal-only result sink passes a first teardown
failure back to the enclosing owner boundary. Keeping an upgraded scheduler
alive as a recovery shortcut would keep weak authority usable and is rejected.

`UiRuntime::pump` retains the frame transaction. Rejection creates no timestamp
or commit guard and runs no deferred-grant anchor. Admitted framework guards
restore enclosing state on return or unwind. Its internal result is a boolean,
so deferred native-grant failures after scheduler return cannot destroy an
opaque pipeline result. A headless host's UI runtime uses the same owner execution seam.

Physical pacing remains in presentation clocks and host drivers. Unsupported
performance-mode requests have no executor policy consumer and are removed;
the scheduler does not claim to tune a runtime by storing a request counter.

## Consequences

Hosts migrate raw phase driving to complete owner operations; producer handles
cannot independently consume demand or poll owner tasks. Preparation and
pipeline are fixed semantic slots, not caller-maintained phase tokens.
Retirement can withdraw future admissions during a synchronous callback, but
cannot preempt that callback or roll back application side effects.

ADR-0127's exceptional retention is deliberate leakage. Containment cannot
rescue opaque aggregate destruction that double-panics internally, user code
that double-panics, or `panic=abort`. Native callback survival remains the
host's contract. Cross-target typechecking does not establish live native
recovery behavior.

## Verification

`crates/flui-scheduler/tests/owner_callbacks.rs` observes nested frame/background refusal, permanent
retirement, produced-result custody and live completion-envelope custody after
a nested caught failure. `admitted_frame_preparation_contract` and
`crates/flui-scheduler/tests/owner_background.rs` cover admitted preparation and wake recovery.
`crates/flui-scheduler/tests/owner_retirement_custody.rs` covers finished and cancelled futures,
callback and lifecycle-listener removal, hook replacement, eager completion,
and nested frame/background refusal from transient callbacks, task polls and
post-frame callbacks. The runtime
`ui_runtime::tests` (`crates/flui-runtime/src/ui_runtime/tests/mod.rs`) observes text-store deferred grants and animation
time through rejected native-style reentry. These are behavioral contracts;
passing compilation alone does not establish their implementation.

# ADR-0178: Notification delivery preserves the enclosing first failure

- **Status:** Accepted (2026-10-09)
- **Date:** 2026-10-08
- **Supersedes:** [ADR-0109](ADR-0109-notification-channel-surface.md), decisions 3–4's
  swallowed listener failure and snapshot disposal behavior.
- **Superseded-by:** [ADR-0219](ADR-0219-required-observer-registration.md), the default relay
  adapter only.
- **Superseded-by:** [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md),
  only where opaque payloads keep ADR-0119's retention and where opaque custody and outgoing
  ownership are retained after a caught failure: a superseded payload goes to `discard_payload`,
  and the rest is destroyed under the round's containment.
- **Related:** [ADR-0119](ADR-0119-inert-panic-payload-retirement.md),
  [ADR-0127](ADR-0127-exceptional-path-retention.md),
  [ADR-0177](ADR-0177-controller-ordered-delivery.md),
  [ADR-0199](ADR-0199-presentation-sampling-recovery.md)

## Context

Animation value delivery uses the foundation notification channel. Swallowing a
value-listener panic loses the frame's first failure, while disposing a channel
and continuing its old snapshot invokes subscriptions whose owner has retired.
A healthy tail can also add and immediately remove an opaque capture after a
failure was caught. At that point `thread::panicking()` is false, so treating
retirement as healthy can introduce another failure or abort.

## Decision

`Notifier` owns a registration-ordered snapshot for each synchronous notification.
Notification channels and their callbacks are owner-local `Rc` values; internal
state uses `Cell` and `RefCell`. Worker wake capabilities remain separately
`Send + Sync` and do not retain channel storage.
It rechecks live membership and disposal before each invocation. Removal or
disposal withdraws admission immediately; additions first participate in a later
round. Arguments remain borrowed: neither `Clone` nor a static argument type is
required. Reentrant generic notifications may borrow a different argument, so
the generic channel does not invent an owned argument queue.

The first listener failure is captured before diagnostics. Delivery continues
through healthy live listeners, then resumes that failure. Subsequent callback,
diagnostic and retirement failures cannot replace it. Exact text payloads may
retire normally when superseded; opaque payloads retain ADR-0119's policy.

The foundation `panic::PanicRecovery` owns the first failure and alone completes
delivery. Its `RecoveryScope` lends that custody without owning a payload or a
completion capability. Animation controller delivery and AnimationRegistry borrow it through their actual
call paths. A notifier entered during an earlier frame failure inherits that
custody. Channel-local delivery depth and a failure latch cover nested calls
through independent handles to the same channel; no production ambient recovery
registry or process-global failure flag is introduced. Each active channel lends
its failure signal to the enclosing recovery for its whole notification and
retirement scope. Capturing or inheriting a failure marks every active signal
immediately, before diagnostics or another callback can reenter ancestor cleanup.
Only the outermost delivery of a channel clears its signal. The scoped signals
retain neither channel storage nor owners and preserve the recovery's `Send`
capability. Each link borrows its channel's atomic signal and the enclosing
stack-local link. Nesting does not grow a heap collection; the borrow checker
prevents a scope or signal reference from escaping its synchronous delivery.

Framework relays borrow this same context through `Listenable::listen_with_recovery`
and an animation's relays through `Animation::listen_status_with_recovery`. User listeners
retain their ordinary callback signature and hold the owned `Subscription` the
required registration returns ([ADR-0109](ADR-0109-notification-channel-surface.md)
decision 5 states the trait's method surface; [ADR-0219](
ADR-0219-required-observer-registration.md) remains this relay custody's
record). Both kinds share the channel's membership, ordering and retirement
storage. Every listenable, including one outside the framework, must decide
where its relays run; there is no default that silently opens a fresh recovery. Framework listenables forward relays to
the channel that notifies, so a chain of wrappers never starts a fresh recovery
after an earlier parent failure. A source that does not notify through a
foundation channel opens its own scope at its boundary with
`RecoveryScope::boundary`. `RecoveryScope` is documented public API for these
reasons.

Reentrant owner cleanup can inherit an active channel's failure latch without
borrowing its storage across user code. No payload is copied: the original
enclosing context remains responsible for completing its failure boundary.
Standalone notification resumes the first failure; runtime sampling consumes
the enclosing owned failure as a typed report under ADR-0199. Neither path
changes delivery membership, first-cause authority or retirement policy. Proxy
swaps admit queued value and status notifications with committed status
membership; reentrant swaps append so the last committed parent's status is
the last announced status.

Driven-controller and typed-value teardown withdraws the seat and closes the
kernel before retiring outgoing ownership. Registry captures, motion and exact
target storage join the controller's committed delivery FIFO. If teardown runs
inside a value listener, status listener, continuation or waiter, physical
retirement waits until that enclosing round has captured its first failure.
Opaque custody is then retained after a failure; healthy resources retire
individually through the same borrowed recovery. This requires no ambient
failure flag, and cleanup metadata does not allocate on a steady-state frame.

Wrapper lifetime belongs to a shared owner allocation, independently of the
temporary storage references a notification needs. Final owner destruction
withdraws channel membership before parent detachments and capture retirement.
Reverse, curved and tween wrappers share the same parent-link owner. Switch
dispatch borrows separate state storage, so a callback cannot accidentally
extend the wrapper's owning lifetime. A last owner released by its own listener
silences the rest of that round, including during an earlier parent failure.

Pending scroll commands are owner-local. Replacement commits the incoming
command and extracts outgoing ownership before invoking its curve's destructor.
A command's `ScrollOffsetWriter` write, with ScrollPosition's widget and
viewport notifications, runs inside the enclosing command operation's
RecoveryScope, so a retirement failure cannot erase
accepted delivery or make observer retirement appear healthy. Each command
admission owns a fresh pointer identity; the pending slot retains that identity
after servicing, with no wrapping counter. A jump commits before calling its
driver's cancellation hook and publishes pixels only if still current after
that callback. It publishes before retiring the displaced pending command;
a newer command admitted by that retirement remains authoritative. For a
queued animation, retirement precedes the wake that services the latest command.
Both paths complete accepted delivery before resuming their first failure.

During a notification, outgoing callback ownership waits until the outermost
round retires it. Snapshot and outgoing captures retire outside state borrows,
in registration order, while the failure context is still authoritative. Healthy
destruction is preserved. After a caught failure, opaque outgoing ownership is
retained instead of running arbitrary destructors.

`ChangeNotifier` exposes hidden custody-transfer methods for framework callers:
withdraw one listener, all listeners, or dispose and withdraw them. The caller
must own the returned callbacks until its enclosing recovery retires them.
Animation uses these methods to commit value-listener removal and disposal
immediately while placing outgoing custody into its existing delivery FIFO.
Disposed controllers refuse later mutations and listener admission.

Framework cleanup rounds also lend this custody to subscription cancellation.
`Subscription::detach_with_recovery` on a source-bound subscription withdraws its removal authority before
calling the source. A value listener's owned `Subscription` withdraws through
its own channel: inside a round the withdrawn callback joins that round's
retirement, so its outgoing capture retires with the round's containment, and
outside a round it retires at once ([ADR-0109](
ADR-0109-notification-channel-surface.md) decision 5 states this owned form).
Hero teardown uses the cancellation seam so one failed cancellation cannot skip
overlay withdrawal, placeholder restoration or the remaining flights. Outgoing
owners retire through that same context; cancellation and restoration complete
before it resumes its first failure.

Ticker start and stop also join that FIFO. The run and its completer are committed
before a platform wake hook runs, and no controller borrow is held across the
hook. A stale queued start checks the installed run's generation and liveness.
The ticker callback holds weak controller state and notifier references, so an
active ticker cannot retain the controller's last owner. Last-owner destruction
withdraws resources and cancels the run before retiring captures.

## Verification and limits

The public `notifier_ownership_and_recovery` family checks failure propagation,
healthy tails, disposed snapshots, late capture removal, borrowed arguments,
non-Clone values, hostile payloads, diagnostic competition and terminal recovery.
Its recursive relay case checks that nested completion cannot clear the outer
channel's failure before a newly admitted capture is withdrawn and retired.
`status_delivery_failure_custody` includes value capture retirement after a
status, value or earlier peer failure and verifies the next frame still delivers.
It also covers value and status forwarding through reverse, curved, tween,
proxy and switch wrappers, and an independently nested wrapper chain.
Late parent capture retirement is checked both after a child relay returns and
inside the child's healthy tail, with single and competing callback failures.
The same family verifies last-owner release from both notification channels,
healthy and failed tails, and the next parent notification.
The tests fail when the production behavior is reverted.

`proxy_listener_removal_joins_its_enclosing_cleanup` checks healthy capture
reentry, removal after an earlier failure, competing capture destruction and
fresh healthy cleanup. Hero's private `hero_flight_terminal_retirement` matrix
injects subscription-removal failures into the production teardown path, checks
both heroes and a peer flight are restored, and then admits and cancels a fresh
flight. The private seam supplies a cancellation failure which the route-owned
proxy's built-in status relay does not expose to an application.

`a_steady_state_frame_allocates_nothing` also measures a running controller
forwarding through five reverse wrappers to a live leaf listener. Every measured
frame reaches the leaf and advances its value, with no allocations. The original
delivery code passes this case; a heap-spilling recovery stack fails it.

The public hook read, registry query, stop/replace/dispose and last-controller
drop tests pin ticker admission and lifetime. Callback failures do not change
already-published completion or cancellation outcomes.

`owner_retirement_joins_every_delivery_channel` checks last-owner release through
all four delivery channels, healthy destruction, exceptional target retention
and a fresh healthy owner after recovery. `owner_retirement_keeps_its_first_destructor_failure`
checks competing motion and target destruction. `reentrant_owner_retirement_joins_registry_custody`
checks the outgoing registry captures when a bound owner is released by its
controller's value listener. Reverting the corresponding production cleanup
hunks fails the public regression rows.

The once-per-round settlement fence applies only to a still-eligible run. A
stale settlement record is consumed without deferring cancellation or owned
retirement behind it. `retired_owner_cleanup_passes_a_stale_settlement_fence`
checks reentrant replacement followed by owner release; restoring the
unconditional fence leaves healthy resources retained and fails the row.

Containment starts once control returns from user code. A callback or aggregate
whose destructors double-panic before reaching containment can still abort under
Rust's rules. This record does not adopt every surface or gate in the draft
owner-local UI migration.

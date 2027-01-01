use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::PresentationAddress;
use flui_foundation::panic::{catch, discard_payload};
use flui_runtime::owner::{
    Delivery, InitializationOutcome, InstallInitialization, NativeInstall, OwnerHost,
    PublicationError, RecoveryState, WindowObservation,
};
use flui_runtime::testing::{HostCall, ScriptedHost, ScriptedInstall};
use flui_runtime::ui_runtime::UiRuntime;

use crate::owner_publication::{runtime, window};

static_assertions::assert_not_impl_any!(Box<dyn NativeInstall>: Clone, Send, Sync);

fn publish(owner: &OwnerHost, runtime: UiRuntime) -> PresentationAddress {
    let prepared = owner.prepare_runtime(runtime);
    owner.publication(prepared).expect("a free owner").commit()
}

fn draw(owner: &OwnerHost, address: PresentationAddress, host: &ScriptedHost) -> Delivery {
    let frames = owner.frame_dispatcher(address).expect("a routable window");
    frames.deliver(crate::VSYNC, host).expect("an open owner")
}

/// Queue `install` as a sibling of `beside`, from inside a turn.
fn queue_beside(
    owner: &OwnerHost,
    beside: PresentationAddress,
    install: ScriptedInstall,
    host: &ScriptedHost,
) -> PresentationAddress {
    let prepared = owner
        .prepare_presentation(beside, window())
        .expect("a sibling");
    let address = prepared.address();
    let queued = owner.queue_install(prepared, Box::new(install), host);
    assert_eq!(queued.expect("admitted"), Delivery::Queued);
    address
}

/// The calls of installations, and what the test wrote, by name.
fn steps(host: &ScriptedHost) -> Vec<&'static str> {
    let calls = host.calls();
    let steps = calls.iter().filter_map(|call| match call {
        HostCall::Mark(mark) => Some(*mark),
        HostCall::Commit(..) => Some("commit"),
        HostCall::CommitRefused(..) => Some("refused"),
        HostCall::Finish(..) => Some("finish"),
        HostCall::Cancel(..) => Some("cancel"),
        _ => None,
    });
    steps.collect()
}

fn cancellations(host: &ScriptedHost) -> Vec<RecoveryState> {
    let calls = host.calls();
    let recoveries = calls.iter().filter_map(|call| match call {
        HostCall::Cancel(_, recovery) => Some(*recovery),
        _ => None,
    });
    recoveries.collect()
}

fn failure_of<T: std::fmt::Debug>(run: impl FnOnce() -> T) -> Option<&'static str> {
    let payload = catch(run).err()?.into_payload();
    let text = payload.downcast_ref::<&str>().copied();
    discard_payload(payload);
    text
}

/// A host whose frame queues two siblings of the window drawn.
fn queueing_two(owner: &OwnerHost) -> ScriptedHost {
    let owner = owner.clone();
    ScriptedHost::new().on_frame(move |host, address, _| {
        host.mark("frame entered");
        for _ in 0..2 {
            queue_beside(&owner, address, host.install(), host);
        }
        host.mark("frame returned");
    })
}

#[test]
fn prepared_sibling_commits_follow_the_frame_in_one_fifo() {
    let owner = OwnerHost::new();
    let initial = publish(&owner, runtime());
    let host = queueing_two(&owner);
    draw(&owner, initial, &host);
    assert_eq!(
        steps(&host),
        [
            "frame entered",
            "frame returned",
            "commit",
            "finish",
            "commit",
            "finish"
        ]
    );
    let published: Vec<_> = host
        .calls()
        .iter()
        .filter_map(|call| match call {
            HostCall::Commit(address, _) => Some(*address),
            _ => None,
        })
        .collect();
    assert_ne!(published[0], published[1]);
    for address in published {
        owner
            .frame_dispatcher(address)
            .expect("each committed sibling is routable");
    }
    assert!(!host.calls().contains(&HostCall::RequestContinuation));
}

#[test]
fn shutdown_cancels_every_pending_bundle_before_checkout_returns() {
    let owner = OwnerHost::new();
    let initial = publish(&owner, runtime());
    let host = {
        let owner = owner.clone();
        ScriptedHost::new().on_frame(move |host, address, _| {
            for _ in 0..2 {
                let count = owner.clone();
                let install = host.install().on_cancel(move |_| {
                    assert_eq!(count.runtime_count(), 0, "admission is withdrawn first");
                });
                queue_beside(&owner, address, install, host);
            }
            owner.shutdown(host);
            host.mark("frame returned");
        })
    };
    draw(&owner, initial, &host);
    let calls = host.calls();
    let retired = calls
        .iter()
        .position(|call| matches!(call, HostCall::RetireHost(..)));
    let cancelled = calls
        .iter()
        .position(|call| matches!(call, HostCall::Cancel(..)));
    assert!(
        retired.is_some() && retired < cancelled,
        "native routing is withdrawn first: {calls:?}"
    );
    assert_eq!(steps(&host), ["cancel", "cancel", "frame returned"]);
    assert_eq!(owner.runtime_count(), 0);
}

#[test]
fn foreign_owner_refusal_returns_both_halves_for_retry() {
    let owner = OwnerHost::new();
    let other = OwnerHost::new();
    let host = ScriptedHost::new();
    let refused = other
        .queue_install(
            owner.prepare_runtime(runtime()),
            Box::new(host.install()),
            &host,
        )
        .expect_err("foreign host");
    assert_eq!(refused.error, PublicationError::ForeignOwner);
    assert_eq!(host.calls(), [], "no step ran");
    let retried = owner.queue_install(refused.prepared, refused.native, &host);
    assert_eq!(retried.expect("the exact owner"), Delivery::Driven);
    assert_eq!(steps(&host), ["commit", "finish"]);
    assert_eq!((owner.runtime_count(), other.runtime_count()), (1, 0));
}

#[test]
fn cancellation_failures_preserve_the_first_and_finish_the_pending_tail() {
    for failures in [1, 2] {
        let owner = OwnerHost::new();
        let initial = publish(&owner, runtime());
        let host = {
            let owner = owner.clone();
            ScriptedHost::new().on_frame(move |host, address, _| {
                for (index, failure) in ["first cancellation", "second cancellation"]
                    .into_iter()
                    .enumerate()
                {
                    let install = host.install().on_cancel(move |_| {
                        if index < failures {
                            std::panic::panic_any(failure);
                        }
                    });
                    queue_beside(&owner, address, install, host);
                }
                owner.shutdown(host);
            })
        };
        let failure = failure_of(|| draw(&owner, initial, &host));
        assert_eq!(failure, Some("first cancellation"));
        assert_eq!(
            cancellations(&host),
            [RecoveryState::Healthy, RecoveryState::PreservingFailure]
        );
        assert_eq!(
            host.calls().last(),
            Some(&HostCall::AfterTurn(RecoveryState::PreservingFailure))
        );
        assert_eq!(owner.runtime_count(), 0);
    }
}

/// Runs its closure when it is dropped.
struct OnDrop<F: Fn()>(F);

impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// A runtime that owns `capture`, and drops it with itself.
fn runtime_owning(capture: impl Sized + 'static) -> UiRuntime {
    let runtime = runtime();
    runtime
        .owner_frame()
        .post_frame_handle()
        .schedule(move |_| drop(capture))
        .expect("a callback admitted");
    runtime
}

#[test]
fn native_shutdown_covers_all_presentations_and_preserves_its_failure() {
    for fail in [false, true] {
        let owner = OwnerHost::new();
        let host = {
            let owner = owner.clone();
            ScriptedHost::new().on_frame(move |host, address, _| {
                for _ in 0..2 {
                    let install = host.install().on_cancel(move |_| {
                        if fail {
                            std::panic::panic_any("cancellation");
                        }
                    });
                    queue_beside(&owner, address, install, host);
                }
                owner.shutdown(host);
            })
        };
        let host = {
            let owner = owner.clone();
            host.on_retire_host(move |host, _, _| {
                assert_eq!(owner.runtime_count(), 0);
                owner.shutdown(host);
                if fail {
                    std::panic::panic_any("native retirement");
                }
            })
        };
        let runtimes = [(), ()].map(|()| {
            let host = host.clone();
            runtime_owning(OnDrop(move || host.mark("runtime retired")))
        });
        let [first_runtime, second_runtime] = runtimes;
        let initial = publish(&owner, first_runtime);
        let sibling = owner
            .publication(
                owner
                    .prepare_presentation(initial, window())
                    .expect("sibling"),
            )
            .expect("publish sibling")
            .commit();
        let independent = publish(&owner, second_runtime);

        let mut delivered = None;
        let failure = failure_of(|| delivered = Some(draw(&owner, initial, &host)));
        assert_eq!(failure, fail.then_some("native retirement"));
        assert_eq!(delivered, (!fail).then_some(Delivery::Driven));
        let recovery = if fail {
            RecoveryState::PreservingFailure
        } else {
            RecoveryState::Healthy
        };
        assert_eq!(cancellations(&host), [recovery; 2]);
        let calls = host.calls();
        let retired =
            HostCall::RetireHost(vec![initial, sibling, independent], RecoveryState::Healthy);
        assert_eq!(calls[1], retired, "before any runtime: {calls:?}");
        assert_eq!(
            host.marks(),
            ["runtime retired"; 2],
            "the resident runtime and the leased one"
        );
        owner.shutdown(&host);
        let shutdowns = host.count(|call| matches!(call, HostCall::RetireHost(..)));
        assert_eq!(shutdowns, 1, "shutdown is one-shot");
    }
}

/// An installation whose end is counted: by its receipt, or by its drop where no step settles it.
fn counted(host: &ScriptedHost, ended: &Rc<Cell<usize>>) -> ScriptedInstall {
    let ended = Rc::clone(ended);
    let end = OnDrop(move || ended.set(ended.get() + 1));
    host.install().on_finish(move |_, _| drop(end))
}

/// The native half is dropped where its commit panics, and where its owner is
/// dropped with the installation in the queue: nothing keeps it from answering whoever waits.
#[test]
fn an_installation_that_is_lost_is_dropped() {
    let host = ScriptedHost::new();
    let owner = OwnerHost::new();
    let ended = Rc::new(Cell::new(0));
    let install = counted(&host, &ended).on_commit(|_| std::panic::panic_any("commit"));
    let prepared = owner.prepare_runtime(runtime());
    let failure = failure_of(|| owner.queue_install(prepared, Box::new(install), &host));
    assert_eq!((failure, ended.get()), (Some("commit"), 1));
    assert_eq!(owner.runtime_count(), 0);
    assert_eq!(
        steps(&host),
        ["commit"],
        "no receipt of what was not published"
    );

    // A failure of the host ends the turn with the installation still in the queue.
    let primary = publish(&owner, runtime());
    let (held, end) = (owner.clone(), Rc::clone(&ended));
    let host = ScriptedHost::new()
        .refusing_continuations()
        .on_frame(move |host, address, _| {
            queue_beside(&held, address, counted(host, &end), host);
        })
        .after_turn(|_, _| std::panic::panic_any("after the turn"));
    let failure = failure_of(|| draw(&owner, primary, &host));
    assert_eq!(failure, Some("after the turn"));
    assert_eq!(host.count(|call| matches!(call, HostCall::Commit(..))), 0);
    assert_eq!(ended.get(), 1, "it still waits");
    drop((host, owner));
    assert_eq!(ended.get(), 2, "dropped with its owner");
}

/// A proposal whose destructor panics does not keep the next installation from its cancellation.
#[test]
fn a_proposal_that_panics_as_it_is_dropped_does_not_stop_the_next_cancellation() {
    let owner = OwnerHost::new();
    let initial = publish(&owner, runtime());
    let host = {
        let owner = owner.clone();
        ScriptedHost::new().on_frame(move |host, _, _| {
            let proposals = [
                runtime_owning(OnDrop(|| std::panic::panic_any("first proposal"))),
                runtime(),
            ];
            for proposal in proposals {
                let install = Box::new(host.install().on_cancel(|host| host.mark("cancelled")));
                let prepared = owner.prepare_runtime(proposal);
                owner
                    .queue_install(prepared, install, host)
                    .expect("admitted");
            }
            owner.shutdown(host);
        })
    };
    let failure = failure_of(|| draw(&owner, initial, &host));
    assert_eq!(failure, Some("first proposal"));
    assert_eq!(steps(&host), ["cancel", "cancel", "cancelled"]);
}

/// The owner shut down by an installation's own step: before the publication it is refused, after
/// it the receipt is still settled, once.
#[test]
fn an_installation_may_shut_its_owner_down() {
    let owner = OwnerHost::new();
    let host = ScriptedHost::new();
    let closing = owner.clone();
    let install = host.install().on_commit(move |host| closing.shutdown(host));
    let prepared = owner.prepare_runtime(runtime());
    let address = prepared.address();
    owner
        .queue_install(prepared, Box::new(install), &host)
        .expect("admitted");
    assert!(
        host.calls()
            .contains(&HostCall::CommitRefused(address, PublicationError::Closed))
    );
    assert_eq!(steps(&host), ["commit", "refused"]);

    let owner = OwnerHost::new();
    let host = ScriptedHost::new();
    let closing = owner.clone();
    let install = host
        .install()
        .on_finish(move |host, _| closing.shutdown(host));
    owner
        .queue_install(owner.prepare_runtime(runtime()), Box::new(install), &host)
        .expect("admitted");
    assert_eq!(steps(&host), ["commit", "finish"]);
    assert_eq!(owner.runtime_count(), 0);
}

/// An installation queued by another's commit takes its own turn, after the first has ended.
#[test]
fn a_commit_may_queue_another_installation() {
    let owner = OwnerHost::new();
    let host = ScriptedHost::new();
    let queueing = owner.clone();
    let install = host.install().on_commit(move |host| {
        let prepared = queueing.prepare_runtime(runtime());
        let queued = queueing.queue_install(prepared, Box::new(host.install()), host);
        assert_eq!(queued.expect("admitted"), Delivery::Queued);
    });
    owner
        .queue_install(owner.prepare_runtime(runtime()), Box::new(install), &host)
        .expect("admitted");
    assert_eq!(steps(&host), ["commit", "finish", "commit", "finish"]);
    assert_eq!(owner.runtime_count(), 2);
}

/// How a sibling's installation beside a primary ended.
struct SiblingInstalled {
    outcomes: Vec<InitializationOutcome>,
    sibling: PresentationAddress,
    primary: PresentationAddress,
    /// The addresses the contained failures were reported against.
    reports: Vec<PresentationAddress>,
    /// Whether the owner's turn resumed a failure to its host.
    resumed: bool,
}

/// Install a sibling beside a primary that `prepare` sets up.
fn install_beside(prepare: impl FnOnce(&UiRuntime)) -> SiblingInstalled {
    let runtime = runtime();
    let reports = Rc::new(RefCell::new(Vec::new()));
    let reported = Rc::clone(&reports);
    runtime.set_frame_failure_handler(Some(flui_runtime::frame_failure::FrameFailureHandler::new(
        move |report| {
            reported.borrow_mut().push(report.address);
        },
    )));
    prepare(&runtime);
    let owner = OwnerHost::new();
    let primary = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("initial runtime")
        .commit();
    let outcomes = Rc::new(RefCell::new(Vec::new()));
    let installed = Rc::new(Cell::new(None));
    let host = {
        let owner = owner.clone();
        let (outcomes, installed) = (Rc::clone(&outcomes), Rc::clone(&installed));
        ScriptedHost::new().on_frame(move |host, address, _| {
            let outcomes = Rc::clone(&outcomes);
            let install = host
                .install()
                .starting_with(|address| InstallInitialization {
                    address,
                    observations: vec![WindowObservation::Snapshot {
                        execution: flui_platform::WindowExecutionState::Running,
                        focused: true,
                        visible: true,
                    }],
                    lifecycle: None,
                })
                .on_finish(move |_, outcome| outcomes.borrow_mut().push(outcome));
            installed.set(Some(queue_beside(&owner, address, install, host)));
        })
    };
    let dispatcher = owner.frame_dispatcher(primary).expect("frame");
    let mut resumed = flui_foundation::panic::FirstPanic::new();
    resumed.contain(|| dispatcher.deliver(crate::VSYNC, &host).expect("delivery"));
    let resumed = match resumed.into_payload() {
        Some(payload) => {
            flui_foundation::panic::discard_payload(payload);
            true
        }
        None => false,
    };
    SiblingInstalled {
        outcomes: outcomes.take(),
        sibling: installed.get().expect("the sibling committed"),
        primary,
        reports: reports.take(),
        resumed,
    }
}

/// A new window that takes the focus steps its focused sibling down to
/// `Inactive`. A sibling's lifecycle subscriber that panics there fails the sibling, not
/// the installation: its failure is reported against the sibling, which keeps
/// the state it committed, and the new window is ready. A failure the
/// snapshot's pass owns, as a lifecycle listener of the whole application,
/// still fails the installation.
#[test]
fn a_siblings_failure_in_a_new_windows_snapshot_is_the_siblings() {
    use flui_platform::WindowExecutionState::Running;
    use flui_runtime::owner::InitializationOutcome::{Failed, Ready};
    use flui_scheduler::AppLifecycleState::{Detached, Hidden, Inactive};
    use std::rc::Rc;

    let seen = Rc::new(RefCell::new(Vec::new()));
    let subscription = RefCell::new(None);
    let installed = install_beside(|runtime| {
        runtime.synchronize_window_snapshot(runtime.presentation_id(), Running, true, true);
        let seen = Rc::clone(&seen);
        let (_, subscribed) = runtime
            .widgets()
            .with_build_owner(flui_view::__runtime::BuildOwner::lifecycle_handle)
            .expect("presentation lifecycle handle")
            .subscribe(move |state| {
                seen.borrow_mut().push(state);
                assert_ne!(state, Inactive, "the sibling's subscriber fails");
            })
            .expect("lifecycle subscription while open");
        *subscription.borrow_mut() = Some(subscribed);
    });
    assert_eq!(installed.outcomes, [Ready], "the new window installs");
    assert!(!installed.resumed, "the sibling's failure stays contained");
    assert_eq!(
        installed.reports,
        [installed.primary],
        "the failure is the sibling's, not {:?}'s",
        installed.sibling
    );
    // `Inactive` is the state of a visible window without focus: the
    // sibling's focus moved and its lifecycle step committed before its
    // subscriber failed. The subscription outlives the runtime, so the
    // runtime's teardown after the install delivers its terminal `Detached`.
    assert_eq!(*seen.borrow(), [Inactive, Detached]);

    // The primary is hidden, so the new window moves the application from
    // Hidden through Inactive; the application's listener fails there.
    let listening = RefCell::new(None);
    let installed = install_beside(|runtime| {
        runtime.synchronize_window_snapshot(runtime.presentation_id(), Running, false, false);
        assert_eq!(runtime.scheduler().lifecycle_state(), Hidden);
        *listening.borrow_mut() = Some(runtime.scheduler().listen_lifecycle_state(|state| {
            assert_ne!(state, Inactive, "the application's listener fails");
        }));
    });
    assert_eq!(
        installed.outcomes,
        [Failed],
        "the pass's own failure fails the install"
    );
    assert!(
        installed.resumed,
        "the owner's turn resumes the installation's failure"
    );
    assert_eq!(
        installed.reports,
        [installed.sibling],
        "reported against the window installing"
    );
}

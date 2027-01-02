//! The one place that runs a window method: the row of the protocol's table a call is, run with
//! the hold its words name (ADR-0421 §3).
//!
//! Only this module makes a [`Dispatching`], and [`LeaseHold::of`] takes one, so a handler has the hold
//! of its row and cannot make itself another.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::PresentationId;
use flui_foundation::panic::{FirstPanic, catch};
use flui_protocol::error::ErrorObject;
use flui_protocol::method::{self, Method, MethodEffect};
use flui_protocol::session::{ClientRole, WindowHolds};
use flui_view::__runtime::{LeaseId, Reply, TakenCall, WindowCall};

use super::{Annotate, Annotations, Answer, PanicAnswer, Serve, ServeContext};
use crate::ui_runtime::UiRuntime;
use crate::ui_runtime::agent::{self, AgentError, ReplySender, send_reply};
use crate::ui_runtime::agent_lease::{Kind, LeaseHold, hold};
use crate::ui_runtime::commands::DrainReport;

/// What makes a [`LeaseHold`]: only the dispatch of a row has one.
pub(in crate::ui_runtime) struct Dispatching(());

/// The kind of hold a row's words name.
macro_rules! kind {
    (leaves nothing $(needs $authority:ident)?) => {
        hold::Nothing
    };
    ($verb:ident input) => {
        hold::Input
    };
    ($verb:ident clock) => {
        hold::Clock
    };
    ($verb:ident span) => {
        hold::Span
    };
    ($verb:ident recording) => {
        hold::Recording
    };
    ($verb:ident subscription) => {
        hold::Subscription
    };
    ($verb:ident overlay) => {
        hold::Overlay
    };
    ($verb:ident emulation) => {
        hold::Emulation
    };
    ($verb:ident dialog) => {
        hold::Dialog
    };
}

/// Runs one row of the table's window methods with the hold its words name: a row whose effect is
/// `Annotates` through `run_annotation`, which needs an [`Annotate`] impl, and any other through
/// `run_window_method`, which needs a [`Serve`] impl.
macro_rules! run_row {
    (Annotates, [$($leaves:ident)+], $runtime:expr, $ty:ident, $presentation:ident, $params:ident, $lease:ident, $role:ident, $reply:ident, $report:ident) => {
        $runtime.run_annotation::<method::$ty, kind!($($leaves)+)>(
            $presentation,
            $params,
            $lease,
            $reply,
            $report,
        )
    };
    ($effect:ident, [$($leaves:ident)+], $runtime:expr, $ty:ident, $presentation:ident, $params:ident, $lease:ident, $role:ident, $reply:ident, $report:ident) => {
        $runtime.run_window_method::<method::$ty, kind!($($leaves)+)>(
            $presentation,
            $params,
            $lease,
            $role,
            $reply,
            $report,
        )
    };
}

/// Whether this build's windows answer one row of the table's window methods: an annotating
/// row always, since dispatch does not compile without its [`Annotate`] impl, and any other as
/// its [`Serve`] impl says.
macro_rules! answers_row {
    (Annotates, $ty:ident) => {
        true
    };
    ($effect:ident, $ty:ident) => {
        <method::$ty as Serve>::ANSWERS
    };
}

impl UiRuntime {
    /// Runs the annotating method `M` on `params` in `presentation` and answers `reply`: the
    /// handler is given the presentation's annotations and nothing else, and the frame a change
    /// owes is requested once the answer is sent ("Annotations" in the docs of [`agent_serve`](super)).
    fn run_annotation<M: Annotate<Hold = K>, K: Kind>(
        &self,
        presentation: PresentationId,
        params: M::Params,
        lease: LeaseId,
        reply: Reply<M::Output>,
        report: &mut DrainReport,
    ) {
        const {
            assert!(
                matches!(<M as Method>::EFFECT, MethodEffect::Annotates),
                "only a method that annotates is served from the annotations alone"
            );
        };
        let window = agent::window_of(presentation);
        let Some(state) = self.presentations.get(presentation) else {
            // Accepted earlier, but the presentation closed first.
            reply.send(Err(AgentError::PresentationGone.into_error(window)));
            report.dropped_stale += 1;
            return;
        };
        // An annotation reports no element handle.
        let reply = ReplySender::new(reply, window, agent::issued_of(state), |_, _| {});
        let annotations = Annotations {
            presentation: state,
            held: LeaseHold::of(&Dispatching(()), state, lease),
        };
        let annotated = catch(|| M::annotate(annotations, params));
        match annotated {
            Ok(result) => {
                report.invoked += 1;
                let changed = matches!(result, Ok((_, true)));
                send_reply(&reply, None, result.map(|(output, _)| output));
                if changed {
                    // The wake reaches the platform, which must not stand between the request
                    // and its answer.
                    self.request_redraw_for(state);
                }
            }
            Err(payload) => {
                self.fail_agent_job(&reply, None, Err(AgentError::Panicked), payload);
            }
        }
    }

    /// Runs `M` on `params` in `presentation` and answers `reply`: see the docs of
    /// [`agent_serve`](super).
    fn run_window_method<M: Serve<Hold = K>, K: Kind>(
        &self,
        presentation: PresentationId,
        params: M::Params,
        lease: LeaseId,
        role: ClientRole,
        reply: Reply<M::Output>,
        report: &mut DrainReport,
    ) {
        // An annotating method is served from the annotations alone (`run_annotation`), never
        // with the context a `Serve` handler gets.
        const {
            assert!(
                !matches!(<M as Method>::EFFECT, MethodEffect::Annotates),
                "a method that annotates is served by `Annotate`, not `Serve`"
            );
        };
        let window = agent::window_of(presentation);
        let Some(state) = self.presentations.get(presentation) else {
            // Accepted earlier, but the presentation closed first.
            reply.send(Err(AgentError::PresentationGone.into_error(window)));
            report.dropped_stale += 1;
            return;
        };
        if !role.may_call(<M as Method>::EFFECT) {
            // Only the window's driver lease acts (ADR-0421 §1): an observer's lease holds no
            // input and no clock rate.
            reply.send(Err(
                AgentError::NotDriver { method: M::NAME }.into_error(window)
            ));
            report.invoked += 1;
            return;
        }
        if !M::UNDER_A_DIALOG
            && let Some(dialog) = self.dialog_over(state)
        {
            // The system keeps a person from the window too (ADR-0558 §3).
            reply.send(Err(AgentError::UnderADialog { dialog }.into_error(window)));
            report.invoked += 1;
            return;
        }
        let issued = agent::issued_of(state);
        let mut ctx = ServeContext {
            runtime: self,
            state,
            window,
            reply: ReplySender::new(reply, window, Rc::clone(&issued), M::record),
            issued,
            if_panics: PanicAnswer(RefCell::new(AgentError::Panicked)),
            caught: FirstPanic::new(),
            held: LeaseHold::of(&Dispatching(()), state, lease),
            lease,
            role,
            wake_after: false,
        };
        let served = catch(|| M::serve(&mut ctx, params));
        let ServeContext {
            reply,
            if_panics,
            caught,
            wake_after,
            ..
        } = ctx;
        match (served, caught.into_caught()) {
            (Ok(answer), None) => {
                let stale = matches!(answer, Answer::Now(Err(AgentError::PresentationGone)));
                if stale {
                    report.dropped_stale += 1;
                } else {
                    report.invoked += 1;
                }
                if let Answer::Now(result) = answer {
                    send_reply(&reply, None, result);
                }
                if wake_after {
                    self.wake_frame();
                }
            }
            // A step caught a panic and answered with its own failure: that answer goes, and the
            // caught panic continues.
            (Ok(Answer::Now(result)), Some(payload)) => {
                self.fail_agent_job(&reply, None, result, payload);
            }
            // The handler answered its reply or handed it on (to a held act, a queued
            // injection, a parked reading) before the panic was caught: what has it answers
            // it, once, so nothing is answered here and the panic continues.
            (Ok(Answer::Later), Some(payload)) => {
                report.invoked += 1;
                let mut first = FirstPanic::from(payload);
                if wake_after || self.has_queued_work() {
                    first.contain(|| self.sender_prototype.wake_owner());
                }
                first.resume();
            }
            // A caught panic is the first failure; one after it is discarded, contained.
            (Err(second), Some(payload)) => {
                drop(second);
                self.fail_agent_job(&reply, None, Err(if_panics.take()), payload);
            }
            (Err(payload), None) => {
                self.fail_agent_job(&reply, None, Err(if_panics.take()), payload);
            }
        }
    }

    /// Answers `call`, asked through `lease`, at the drain that takes it: the window method it is, run
    /// in `presentation`. A lease no longer in the table (its end or the window's close took it)
    /// is answered `gone`, and a call its asker withdrew is passed over.
    pub(in crate::ui_runtime) fn serve_lease_call(
        &self,
        presentation: PresentationId,
        lease: LeaseId,
        call: WindowCall,
        report: &mut DrainReport,
    ) {
        let Some(call) = call.take() else {
            report.dropped_stale += 1;
            return;
        };
        // The ask of what the lease holds is the one call that is no window method.
        let call = match call.open_holds() {
            Ok(reply) => return self.serve_holds(presentation, lease, &reply, report),
            Err(call) => call,
        };
        let window = agent::window_of(presentation);
        let state = self.presentations.get(presentation);
        let role = state
            .and_then(|state| Self::with_leases(state, |leases| leases.role_of(lease)).flatten());
        let Some(role) = role else {
            let gone = if state.is_some() {
                AgentError::LeaseEnded
            } else {
                AgentError::PresentationGone
            };
            refuse_call(call, &gone.into_error(window));
            report.dropped_stale += 1;
            return;
        };
        macro_rules! dispatch {
            ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {{
                $(
                    let call = match call.open::<method::$ty>() {
                        Ok((params, reply)) => {
                            return run_row!(
                                $effect, [$($leaves)+], self, $ty, presentation, params, lease, role, reply, report
                            );
                        }
                        Err(call) => call,
                    };
                )+
                unreachable!("BUG: a window call is one of the table's window methods: {call:?}");
            }};
        }
        flui_protocol::for_each_window_method!(dispatch)
    }

    /// Answers the ask of what `lease` holds in `presentation` (`session.holds`, ADR-0421 §6) in
    /// the drain that takes it: the lease's record and the input it holds now, with
    /// `input_queued` set while input its earlier calls queued is still to play. A lease no
    /// longer in the table is answered `gone`. A panic while the record is read answers the ask
    /// `platform` (`AgentError::Panicked`) before it continues, so the asker never finds the reply
    /// dropped unsent while the owner lives.
    fn serve_holds(
        &self,
        presentation: PresentationId,
        lease: LeaseId,
        reply: &Reply<WindowHolds>,
        report: &mut DrainReport,
    ) {
        let window = agent::window_of(presentation);
        let read = catch(|| {
            if self.presentations.get(presentation).is_none() {
                return Err(AgentError::PresentationGone);
            }
            self.lease_holds(presentation, lease)
                .ok_or(AgentError::LeaseEnded)
        });
        match read {
            Ok(answer) => {
                if answer.is_ok() {
                    report.invoked += 1;
                } else {
                    report.dropped_stale += 1;
                }
                // The asker's waker runs contained inside the send.
                reply.send(answer.map_err(|error| error.into_error(window)));
            }
            Err(payload) => {
                report.invoked += 1;
                let mut first = FirstPanic::from(payload);
                first.contain(|| reply.send(Err(AgentError::Panicked.into_error(window))));
                if self.has_queued_work() {
                    // The owner wake runs contained before the panic continues.
                    first.contain(|| self.sender_prototype.wake_owner());
                }
                first.resume();
            }
        }
    }
}

/// Answers `call` with `error`, whichever window method it is, or the ask of a lease's holds.
fn refuse_call(call: TakenCall, error: &ErrorObject) {
    let call = match call.open_holds() {
        Ok(reply) => {
            reply.send(Err(error.clone()));
            return;
        }
        Err(call) => call,
    };
    macro_rules! refuse {
        ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {{
            $(
                let call = match call.open::<method::$ty>() {
                    Ok((_, reply)) => {
                        reply.send(Err(error.clone()));
                        return;
                    }
                    Err(call) => call,
                };
            )+
            unreachable!("BUG: a window call is one of the table's window methods: {call:?}");
        }};
    }
    flui_protocol::for_each_window_method!(refuse)
}

/// Whether this build's windows answer the window method named `name`: a method of the table
/// with an impl that answers it.
#[must_use]
pub fn window_answers(name: &str) -> bool {
    macro_rules! answers {
        ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {
            match name {
                $($name => answers_row!($effect, $ty),)+
                _ => false,
            }
        };
    }
    flui_protocol::for_each_window_method!(answers)
}

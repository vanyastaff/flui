//! What one `NSURLSession` task's delegate events leave for the request's
//! thread: the response's head, the body's chunks and the end.
//!
//! The delegate hears each event on the session's queue and the request's
//! thread waits here for it. The model is pure: the task is reached through
//! the closures a caller hands in (`suspend`, `resume`), and what the delegate
//! reads from Foundation through the closure of its step, so the rules run on
//! every host.
//!
//! A delegate method is an OS entry, and a panic in one must still end the
//! transfer: an entry that only answers the session leaves the request's
//! thread waiting for an event that already came. So each step runs contained
//! here, and a step that panicked ends the transfer with
//! [`HttpError::Host`].

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use flui_platform::http::HttpError;

use crate::http::blocking::{Head, Upload};
use crate::owner::panic_boundary::contain_os_entry;

/// Body bytes held between the delegate and the request's thread before the
/// task is suspended.
const SUSPEND_AT: usize = 256 * 1024;

/// Body bytes held below which a suspended task is resumed.
const RESUME_BELOW: usize = 64 * 1024;

/// How long a failed task whose reason its metrics decide waits for them.
/// They are due with the task's end, so the wait only bounds a system that
/// never hands them over.
const METRICS_WAIT: Duration = Duration::from_millis(250);

/// What the delegate does with the task after one of its events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub(super) enum Disposition {
    /// The task goes on.
    Allow,
    /// The task is cancelled: its response is refused, or the delegate's own
    /// step failed and the transfer has ended.
    Cancel,
}

/// What a task's metrics tell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TransferMetrics {
    /// The task's connection carried other tasks beside it.
    pub(super) multiplexed: bool,
    /// How far the task's response got.
    pub(super) reached: ResponseStage,
}

/// How far a task's response got, from what its delegate heard: it only
/// rises.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ResponseStage {
    /// Nothing the delegate heard shows a byte of a response.
    #[default]
    Nothing,
    /// A byte of the response arrived: the session handed its head over, or
    /// the metrics saw the response start. A response whose connection ended
    /// inside its body can end its task with no head handed over, and then
    /// only the metrics know.
    Response,
}

/// How a task ended.
#[derive(Debug)]
enum End {
    /// Completed (`Ok`), failed or cancelled.
    Settled(Result<(), HttpError>),
    /// Failed before its metrics came, for a reason they decide. Apple
    /// documents no order between the metrics and the task's end (the metrics
    /// came first in the runs seen, on macOS 27), so the request's thread
    /// waits for them until `until`.
    AwaitsMetrics {
        /// The failure if the metrics saw no response, or never came.
        without_response: HttpError,
        /// The failure if they saw one start.
        inside_response: HttpError,
        until: Instant,
    },
}

/// One task's transfer, shared by the session's delegate and the request's
/// thread.
#[derive(Default)]
pub(super) struct Transfer {
    state: CrossThreadMutex<TransferState>,
    changed: CrossThreadCondvar,
}

#[derive(Default)]
struct TransferState {
    /// How far the request's body is, until the request's thread takes it.
    upload: Option<Upload>,
    /// The response's head, until the request's thread takes it.
    head: Option<Result<Head, HttpError>>,
    chunks: VecDeque<Vec<u8>>,
    /// The bytes in `chunks`.
    buffered: usize,
    /// The task's connection carried other tasks beside it, once its metrics
    /// said so.
    multiplexed: bool,
    /// How far the task's response got.
    reached: ResponseStage,
    /// The task's metrics came, read or not.
    measured: bool,
    /// The task ended.
    end: Option<End>,
    /// The delegate suspended the task while the buffer is full.
    suspended: bool,
}

impl TransferState {
    /// How the task ended, once its reason is known: a failure that awaits
    /// its metrics is settled without them when their time is up.
    fn ended(&self) -> Option<Result<(), HttpError>> {
        match self.end.as_ref()? {
            End::Settled(end) => Some(end.clone()),
            End::AwaitsMetrics {
                without_response,
                until,
                ..
            } => (Instant::now() >= *until).then(|| Err(without_response.clone())),
        }
    }

    /// Settles an end that awaits the metrics once they came, or once
    /// something else told of a response.
    fn settle_awaited(&mut self) {
        if !self.measured && self.reached == ResponseStage::Nothing {
            return;
        }
        self.end = self.end.take().map(|end| match end {
            End::AwaitsMetrics {
                without_response,
                inside_response,
                ..
            } => End::Settled(Err(match self.reached {
                ResponseStage::Nothing => without_response,
                ResponseStage::Response => inside_response,
            })),
            settled @ End::Settled(_) => settled,
        });
    }
}

impl Transfer {
    fn lock(&self) -> CrossThreadMutexGuard<'_, TransferState> {
        self.state.lock()
    }

    /// Blocks the request's thread until the transfer changed, or the time
    /// of the metrics its end awaits is up.
    fn wait_for_change(&self, state: &mut CrossThreadMutexGuard<'_, TransferState>) {
        if let Some(End::AwaitsMetrics { until, .. }) = state.end {
            // The caller reads the state again whichever ended the wait.
            let _ = self.changed.wait_until(state, until);
        } else {
            self.changed.wait(state);
        }
    }

    /// Records the end, unless the task's end is settled already, and wakes
    /// the request's thread.
    pub(super) fn end(&self, end: Result<(), HttpError>) {
        {
            let mut state = self.lock();
            if !matches!(state.end, Some(End::Settled(_))) {
                state.end = Some(End::Settled(end));
            }
        }
        self.changed.notify_all();
    }

    /// The response's head, on the request's thread: blocks until the
    /// delegate has it, or the task ends without one. `upload` is told what the
    /// delegate hears of the request's body meanwhile.
    pub(super) fn await_head(&self, upload: &dyn Fn(Upload)) -> Result<Head, HttpError> {
        let mut state = self.lock();
        loop {
            if let Some(head) = state.head.take() {
                return head;
            }
            if let Some(end) = state.ended() {
                // A task that ended without a response: its failure, or one
                // the stack never explained.
                return Err(end.err().unwrap_or_else(|| HttpError::Protocol {
                    detail: "the task ended without a response".to_owned(),
                }));
            }
            if let Some(progress) = state.upload.take() {
                // Outside the lock: the call takes the exchange's.
                drop(state);
                upload(progress);
                state = self.lock();
                continue;
            }
            self.wait_for_change(&mut state);
        }
    }

    /// The body's next chunk, on the request's thread, `None` at its end:
    /// blocks until the delegate has one, or the task ends. `resume` resumes
    /// the task once the reader has drained a buffer that suspended it.
    pub(super) fn await_chunk(&self, resume: impl FnOnce()) -> Result<Option<Vec<u8>>, HttpError> {
        let mut state = self.lock();
        loop {
            if let Some(chunk) = state.chunks.pop_front() {
                state.buffered -= chunk.len();
                // Under the lock, ordered after the delegate's suspend.
                if state.suspended && state.buffered < RESUME_BELOW {
                    state.suspended = false;
                    resume();
                }
                return Ok(Some(chunk));
            }
            if let Some(end) = state.ended() {
                return end.map(|()| None);
            }
            self.wait_for_change(&mut state);
        }
    }

    /// The delegate heard the task's response, whose head `read_head` reads:
    /// the head is left for the request's thread, and a head the contract
    /// refuses cancels the task. Either way the response arrived.
    pub(super) fn responded(
        &self,
        read_head: impl FnOnce() -> Result<Head, HttpError>,
    ) -> Disposition {
        let head = contain_os_entry("a URL session task's response", read_head)
            .unwrap_or_else(|| Err(delegate_failed("response")));
        let disposition = if head.is_ok() {
            Disposition::Allow
        } else {
            Disposition::Cancel
        };
        let mut state = self.lock();
        state.head = Some(head);
        state.reached = ResponseStage::Response;
        drop(state);
        self.changed.notify_all();
        disposition
    }

    /// The delegate heard body bytes, which `read_chunk` copies: they wait
    /// for the request's thread, and a buffer at [`SUSPEND_AT`] suspends the
    /// task through `suspend`. A step that failed has lost bytes of the
    /// body, so the transfer ends there and the task is cancelled.
    pub(super) fn received(
        &self,
        read_chunk: impl FnOnce() -> Vec<u8>,
        suspend: impl FnOnce(),
    ) -> Disposition {
        let buffered = contain_os_entry("a URL session task's data", || {
            let chunk = read_chunk();
            let mut state = self.lock();
            if state.end.is_some() {
                return;
            }
            state.buffered += chunk.len();
            state.chunks.push_back(chunk);
            // Under the lock, so a reader's resume cannot run between the
            // flag and the call; neither calls back.
            if !state.suspended && state.buffered >= SUSPEND_AT {
                state.suspended = true;
                suspend();
            }
        });
        if buffered.is_none() {
            self.end(Err(delegate_failed("data")));
            return Disposition::Cancel;
        }
        self.changed.notify_all();
        Disposition::Allow
    }

    /// The delegate heard that `sent` bytes of the request's body went out, of
    /// `whole`.
    pub(super) fn uploaded(&self, sent: i64, whole: i64) {
        self.lock().upload = Some(if sent < whole {
            Upload::Started
        } else {
            Upload::Finished
        });
        self.changed.notify_all();
    }

    /// The delegate heard how the task went; `read` reads its metrics.
    /// Metrics that failed to read tell nothing, and lower no reach. A
    /// failure that awaited them is settled by what they saw.
    pub(super) fn measured(&self, read: impl FnOnce() -> TransferMetrics) {
        let measured = contain_os_entry("a URL session task's metrics", read).unwrap_or_default();
        {
            let mut state = self.lock();
            state.measured = true;
            state.multiplexed = measured.multiplexed;
            state.reached = state.reached.max(measured.reached);
            state.settle_awaited();
        }
        self.changed.notify_all();
    }

    /// Whether the task's connection carried others beside it, once the task
    /// ended.
    pub(super) fn is_multiplexed(&self) -> bool {
        self.lock().multiplexed
    }

    /// The delegate heard the task's end. `read_failure` reads why it
    /// failed, for a response that got that far; `None` is a task that
    /// completed. Where the task's metrics are still to come and could change
    /// the reason, the end awaits them.
    pub(super) fn completed(&self, read_failure: impl Fn(ResponseStage) -> Option<HttpError>) {
        let (reached, open) = {
            let state = self.lock();
            let open = !state.measured && state.reached == ResponseStage::Nothing;
            (state.reached, open)
        };
        let read = contain_os_entry("a URL session task's end", || {
            let failure = read_failure(reached);
            let inside_response = open
                .then(|| read_failure(ResponseStage::Response))
                .flatten();
            (failure, inside_response)
        });
        let end = match read {
            None => Err(delegate_failed("end")),
            Some((Some(without_response), Some(inside_response)))
                if without_response != inside_response =>
            {
                let mut state = self.lock();
                // An abort that came first stands.
                if state.end.is_none() {
                    state.end = Some(End::AwaitsMetrics {
                        without_response,
                        inside_response,
                        until: Instant::now() + METRICS_WAIT,
                    });
                }
                // The metrics may have come while the failure was read.
                state.settle_awaited();
                drop(state);
                self.changed.notify_all();
                return;
            }
            Some((failure, _)) => failure.map_or(Ok(()), Err),
        };
        self.end(end);
    }
}

/// What a transfer ends with when the delegate's own step for `event`
/// panicked: the failure is the client's, outside the exchange.
fn delegate_failed(event: &str) -> HttpError {
    HttpError::Host {
        detail: format!("the URL session delegate failed handling the task's {event}"),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use flui_platform::http::{Headers, StatusCode};

    use super::*;
    use crate::owner::panic_boundary::{AfterPanic, os_entry};

    fn head() -> Head {
        Head {
            status: StatusCode::try_new(200).expect("200 is a status code"),
            headers: Headers::new(),
        }
    }

    /// A delegate method as the session calls it: its body inside the
    /// boundary, which answers the session nothing after a panic.
    fn delegate_method(body: impl FnOnce()) {
        os_entry("a delegate method", (), AfterPanic::Answer(|()| ()), body);
    }

    /// Whether the request's thread has something to wake for.
    fn settled(transfer: &Transfer) -> bool {
        let state = transfer.lock();
        state.head.is_some() || state.end.is_some()
    }

    fn host_failure(result: Result<impl Sized, HttpError>) -> bool {
        matches!(result, Err(HttpError::Host { .. }))
    }

    /// A delegate step that panics still ends the transfer, with the host's
    /// failure, so the request's thread never waits for an event that already
    /// came; and the task it leaves running is cancelled.
    #[test]
    fn a_delegate_step_that_panics_ends_the_transfer() {
        // What a method learned is read outside it: the boundary would keep
        // an assertion's panic inside.
        let transfer = Transfer::default();
        let mut disposition = None;
        delegate_method(|| {
            disposition = Some(transfer.responded(|| panic!("reading the head failed")));
        });
        assert_eq!(disposition, Some(Disposition::Cancel));
        assert!(settled(&transfer), "the response's panic left no head");
        assert!(host_failure(transfer.await_head(&|_| ())));

        let transfer = Transfer::default();
        let _ = transfer.responded(|| Ok(head()));
        assert!(transfer.await_head(&|_| ()).is_ok());
        let _ = transfer.received(|| b"first".to_vec(), || ());
        let mut disposition = None;
        delegate_method(|| {
            disposition = Some(transfer.received(|| panic!("copying the data failed"), || ()));
        });
        assert_eq!(disposition, Some(Disposition::Cancel));
        assert!(settled(&transfer), "the data's panic left the body open");
        assert_eq!(
            transfer.await_chunk(|| ()).ok().flatten().as_deref(),
            Some(&b"first"[..]),
            "the bytes before the lost chunk are the body's"
        );
        assert!(
            host_failure(transfer.await_chunk(|| ())),
            "a body with bytes missing ends in an error, never as complete"
        );

        let transfer = Transfer::default();
        delegate_method(|| transfer.completed(|_| panic!("reading the error failed")));
        assert!(settled(&transfer), "the end's panic left the transfer open");
        assert!(host_failure(transfer.await_head(&|_| ())));
    }

    /// The task's end is what the delegate read for it; the first end stands,
    /// and the chunks before it are read first.
    #[test]
    fn a_task_ends_as_its_delegate_read_it() {
        let transfer = Transfer::default();
        transfer.completed(|_| Some(HttpError::Timeout));
        transfer.end(Err(HttpError::Cancelled));
        assert_eq!(transfer.await_head(&|_| ()).err(), Some(HttpError::Timeout));

        let transfer = Transfer::default();
        assert_eq!(transfer.responded(|| Ok(head())), Disposition::Allow);
        assert_eq!(
            transfer.received(|| b"body".to_vec(), || ()),
            Disposition::Allow
        );
        transfer.completed(|_| None);
        assert!(transfer.await_head(&|_| ()).is_ok());
        assert_eq!(
            transfer.await_chunk(|| ()),
            Ok(Some(b"body".to_vec())),
            "the chunk before the end"
        );
        assert_eq!(transfer.await_chunk(|| ()), Ok(None), "the body's end");

        let transfer = Transfer::default();
        assert_eq!(
            transfer.responded(|| Err(HttpError::Protocol {
                detail: "the response is not HTTP".to_owned()
            })),
            Disposition::Cancel,
            "a head the contract refuses cancels the task"
        );
        assert!(matches!(
            transfer.await_head(&|_| ()),
            Err(HttpError::Protocol { .. })
        ));
    }

    /// What the delegate hears beside the response reaches the request's
    /// thread: how far the body is, each step once, while it waits for the
    /// head, and after the end whether the connection was shared.
    #[test]
    fn a_task_says_how_far_its_body_is_and_what_carried_it() {
        let transfer = Transfer::default();
        assert!(!transfer.is_multiplexed(), "nothing is known yet");
        let told = RefCell::new(Vec::new());
        transfer.uploaded(5, 10);
        let answered = transfer.await_head(&|upload| {
            told.borrow_mut().push(upload);
            match upload {
                Upload::Started => transfer.uploaded(10, 10),
                // The response comes only after the body went out.
                Upload::Finished => {
                    let _ = transfer.responded(|| Ok(head()));
                }
            }
        });
        assert!(answered.is_ok());
        assert_eq!(told.take(), [Upload::Started, Upload::Finished]);

        transfer.measured(|| TransferMetrics {
            multiplexed: true,
            reached: ResponseStage::Response,
        });
        assert!(transfer.is_multiplexed());
        delegate_method(|| transfer.measured(|| panic!("reading the metrics failed")));
        assert!(!transfer.is_multiplexed());
    }

    /// The task's end reads its failure for a response that got as far as
    /// the delegate heard: a head handed over, or metrics that saw the
    /// response start where the session held its head back. What rose stays,
    /// and the metrics count on either side of the end.
    #[test]
    fn a_failure_is_read_for_how_far_the_response_got() {
        /// What the delegate hears.
        type Heard = dyn Fn(&Transfer);
        fn started() -> TransferMetrics {
            TransferMetrics {
                multiplexed: false,
                reached: ResponseStage::Response,
            }
        }
        fn unseen() -> TransferMetrics {
            TransferMetrics::default()
        }
        fn lost(reached: ResponseStage) -> HttpError {
            let detail = "the connection was lost".to_owned();
            match reached {
                ResponseStage::Nothing => HttpError::Connect { detail },
                ResponseStage::Response => HttpError::Protocol { detail },
            }
        }
        let nothing: &Heard = &|_| ();
        let saw_a_response: &Heard = &|transfer| transfer.measured(started);
        let saw_nothing: &Heard = &|transfer| transfer.measured(unseen);
        let failed_to_read: &Heard =
            &|transfer| delegate_method(|| transfer.measured(|| panic!("no metrics")));
        let head_came: &Heard = &|transfer| {
            let _ = transfer.responded(|| Ok(head()));
        };
        let head_refused: &Heard = &|transfer| {
            let _ = transfer.responded(|| Err(HttpError::Cancelled));
        };
        let head_then_nothing: &Heard = &|transfer| {
            let _ = transfer.responded(|| Ok(head()));
            transfer.measured(unseen);
        };
        let cases: [(&str, &Heard, &Heard, ResponseStage); 9] = [
            (
                "metrics saw the response start",
                saw_a_response,
                nothing,
                ResponseStage::Response,
            ),
            (
                "metrics that failed to read",
                failed_to_read,
                nothing,
                ResponseStage::Nothing,
            ),
            (
                "a head handed over, no metrics",
                head_came,
                nothing,
                ResponseStage::Response,
            ),
            (
                "a head the contract refused",
                head_refused,
                nothing,
                ResponseStage::Response,
            ),
            (
                "metrics that saw nothing after a head",
                head_then_nothing,
                nothing,
                ResponseStage::Response,
            ),
            (
                "metrics after the end saw the response start",
                nothing,
                saw_a_response,
                ResponseStage::Response,
            ),
            (
                "metrics after the end saw nothing",
                nothing,
                saw_nothing,
                ResponseStage::Nothing,
            ),
            (
                "metrics after the end failed to read",
                nothing,
                failed_to_read,
                ResponseStage::Nothing,
            ),
            (
                "no metrics at all",
                nothing,
                nothing,
                ResponseStage::Nothing,
            ),
        ];
        for (case, before, after, expected) in cases {
            let transfer = Transfer::default();
            before(&transfer);
            transfer.completed(|got| Some(lost(got)));
            after(&transfer);
            assert_eq!(transfer.await_chunk(|| ()), Err(lost(expected)), "{case}");
        }
    }

    /// Only a failure the metrics can change waits for them: a request that
    /// timed out or was cancelled ends at once, and so does one whose reason
    /// is still open when its caller gives it up.
    #[test]
    fn an_end_the_metrics_cannot_change_does_not_wait_for_them() {
        let read_differently = |reached| {
            Some(match reached {
                ResponseStage::Nothing => HttpError::Timeout,
                ResponseStage::Response => HttpError::Cancelled,
            })
        };
        let known = |transfer: &Transfer| transfer.lock().ended();

        let transfer = Transfer::default();
        transfer.completed(|_| Some(HttpError::Timeout));
        assert_eq!(known(&transfer), Some(Err(HttpError::Timeout)));

        let transfer = Transfer::default();
        transfer.completed(|_| None);
        assert_eq!(known(&transfer), Some(Ok(())));

        let transfer = Transfer::default();
        transfer.completed(read_differently);
        assert_eq!(known(&transfer), None, "the reason awaits the metrics");
        transfer.end(Err(HttpError::Cancelled));
        assert_eq!(known(&transfer), Some(Err(HttpError::Cancelled)));

        let transfer = Transfer::default();
        transfer.completed(|reached| {
            transfer.measured(|| TransferMetrics {
                reached: ResponseStage::Response,
                ..TransferMetrics::default()
            });
            read_differently(reached)
        });
        assert_eq!(
            known(&transfer),
            Some(Err(HttpError::Cancelled)),
            "the metrics came as the failure was read, and saw a response"
        );

        let transfer = Transfer::default();
        transfer.end(Err(HttpError::Cancelled));
        transfer.completed(read_differently);
        assert_eq!(known(&transfer), Some(Err(HttpError::Cancelled)));
    }

    /// A buffer at its limit suspends the task once, and the reader resumes
    /// it once it has drained the buffer below the lower mark.
    #[test]
    fn a_full_buffer_suspends_the_task_until_the_reader_drains_it() {
        const CHUNK: usize = 32 * 1024;
        let transfer = Transfer::default();
        let suspends = Cell::new(0_usize);
        let chunks = SUSPEND_AT / CHUNK + 2;
        for _ in 0..chunks {
            let _ = transfer.received(|| vec![0; CHUNK], || suspends.set(suspends.get() + 1));
        }
        assert_eq!(
            suspends.get(),
            1,
            "suspended at the limit, and not again while suspended"
        );

        let resumes = Cell::new(0_usize);
        let mut left_at_resume = None;
        for read in 1..=chunks {
            let chunk = transfer.await_chunk(|| resumes.set(resumes.get() + 1));
            assert_eq!(
                chunk.map(|chunk| chunk.map(|bytes| bytes.len())),
                Ok(Some(CHUNK))
            );
            if resumes.get() == 1 && left_at_resume.is_none() {
                left_at_resume = Some((chunks - read) * CHUNK);
            }
        }
        assert_eq!(resumes.get(), 1, "resumed once");
        assert_eq!(
            left_at_resume,
            Some(RESUME_BELOW - CHUNK),
            "by the first read that left less than the lower mark"
        );
    }
}

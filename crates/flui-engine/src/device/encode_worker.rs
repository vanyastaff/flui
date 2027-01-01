//! A worker thread that records and finishes command buffers beside the
//! thread that replays the frame (ADR-0432).
//!
//! wgpu validates and encodes a command buffer in `CommandEncoder::finish`
//! (wgpu-core's `encode_commands`), on the thread that calls it, so a
//! recording moved here costs the replaying thread nothing but the hand-over.
//! A recording ([`SideRecording`]) owns what it reads: clones of GPU handles,
//! which are `Send + Sync` on every native target, and plain values (the
//! `job` and `worker-result` kinds of ADR-0323 §2). It borrows nothing of the
//! painter, so the painter's state stays the replaying thread's.
//!
//! Each dispatch is answered once, in dispatch order, and matched to its
//! [`Ticket`]: a frame that unwinds before it joins leaves its answers to the
//! next join, which discards them as stale. At most [`CAPACITY`] recordings
//! are in flight; past that, and wherever no worker runs (wasm32, one core,
//! a refused thread), [`EncodeWorker::dispatch`] hands the recording back and
//! the caller records it on its own thread.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::{marker::PhantomData, num::NonZeroU64};

#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::IdMint;
use flui_foundation::panic::CaughtPanic;

use super::encoder::{FrameCommands, FrameEncoder, GpuWork};
#[cfg(not(target_arch = "wasm32"))]
use super::watch::{EngineCall, EngineCaller};

/// Recordings a worker holds at once: queued and the one it records.
pub(crate) const CAPACITY: usize = 8;

/// The label of the encoder a worker records a recording into.
#[cfg(not(target_arch = "wasm32"))]
const WORKER_ENCODER_LABEL: &str = "FLUI Side Recording Encoder";

/// GPU work recorded off the replaying thread.
///
/// The frame's error window takes only errors raised on the frame's thread
/// (ADR-0460 §1). An error of a worker's encoding is raised on the worker,
/// outside the window, and wgpu raises it again when the frame's thread
/// submits the command buffer, so the frame still learns of it
/// (`a_copy_encoded_on_another_thread_fails_the_frame_with_validation`). A
/// buffer or texture created here would raise an allocation error on the
/// worker alone, which no frame reads, so a recording creates only what it
/// binds here and takes its buffers and textures from the frame's thread.
pub(crate) trait SideRecording: Send + 'static {
    /// Records into `encoder`, creating what it binds on `device`, and
    /// clears what it holds for the next frame, keeping its capacity.
    fn record(&mut self, device: &wgpu::Device, encoder: &mut FrameEncoder);
}

/// The identity of one dispatch, matched against its answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ticket(NonZeroU64);

/// What a joined dispatch gives back: the recording, for its scratch to be
/// reused, its command buffers and the work they tally.
pub(crate) struct JoinedRecording<J> {
    pub(crate) recording: J,
    pub(crate) commands: FrameCommands,
    pub(crate) work: GpuWork,
}

#[cfg(not(target_arch = "wasm32"))]
struct Job<J> {
    ticket: NonZeroU64,
    recording: J,
}

#[cfg(not(target_arch = "wasm32"))]
struct Answer<J> {
    ticket: NonZeroU64,
    outcome: Result<JoinedRecording<J>, CaughtPanic>,
}

#[cfg(not(target_arch = "wasm32"))]
struct Running<J> {
    jobs: Option<mpsc::SyncSender<Job<J>>>,
    answers: mpsc::Receiver<Answer<J>>,
    stopping: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A painter's encode worker, started by its first dispatch.
///
/// Dropped, it closes the worker's queue and waits for the recording in
/// progress: no recording outlives the painter that dispatched it.
pub(crate) struct EncodeWorker<J: SideRecording> {
    #[cfg(not(target_arch = "wasm32"))]
    tickets: IdMint<NonZeroU64>,
    /// Dispatches not yet answered to a join.
    #[cfg(not(target_arch = "wasm32"))]
    in_flight: usize,
    #[cfg(not(target_arch = "wasm32"))]
    running: Option<Running<J>>,
    /// Whether a start was tried: a worker the OS refused, or that a machine
    /// of one core never starts, is not tried again.
    #[cfg(not(target_arch = "wasm32"))]
    started: bool,
    /// Recordings this worker answered, for the integration suite.
    recorded: u64,
    _recording: PhantomData<fn() -> J>,
}

impl<J: SideRecording> Default for EncodeWorker<J> {
    fn default() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            tickets: IdMint::default(),
            #[cfg(not(target_arch = "wasm32"))]
            in_flight: 0,
            #[cfg(not(target_arch = "wasm32"))]
            running: None,
            #[cfg(not(target_arch = "wasm32"))]
            started: false,
            recorded: 0,
            _recording: PhantomData,
        }
    }
}

impl<J: SideRecording> EncodeWorker<J> {
    /// How many recordings the worker answered since the painter was made.
    #[cfg_attr(
        not(feature = "testing"),
        expect(dead_code, reason = "read by the integration suite under `testing`")
    )]
    pub(crate) fn recorded(&self) -> u64 {
        self.recorded
    }

    /// Hands `recording` to the worker over `device`, starting it on the
    /// first call. `Err` hands the recording back when no worker takes it:
    /// none runs here, or [`CAPACITY`] recordings are in flight.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "wasm32 runs no worker; the native build reads and writes the state"
        )
    )]
    pub(crate) fn dispatch(&mut self, device: &wgpu::Device, recording: J) -> Result<Ticket, J> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = device;
            Err(recording)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.in_flight >= CAPACITY {
                return Err(recording);
            }
            // A ticket minted for a dispatch that does not happen is never
            // reissued, so answers still match their tickets.
            let Ok(ticket) = self.tickets.next() else {
                return Err(recording);
            };
            let Some(jobs) = self.start(device).and_then(|running| running.jobs.as_ref()) else {
                return Err(recording);
            };
            match jobs.try_send(Job { ticket, recording }) {
                Ok(()) => {
                    self.in_flight += 1;
                    Ok(Ticket(ticket))
                }
                Err(mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) => {
                    Err(job.recording)
                }
            }
        }
    }

    /// Waits for `ticket`'s answer. An answer to an earlier ticket that no
    /// join took (its frame unwound first) is discarded on the way. `Err`
    /// is the recording's caught panic, for the caller to resume once the
    /// frame's other dispatches are joined.
    ///
    /// # Panics
    /// Panics if `ticket` was not dispatched by this worker or was joined
    /// already: tickets are minted here and moved into their one join.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a ticket is moved into its one join, so it cannot be joined twice"
    )]
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "wasm32 runs no worker; the native build reads and writes the state"
        )
    )]
    pub(crate) fn join(&mut self, ticket: Ticket) -> Result<JoinedRecording<J>, CaughtPanic> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ticket;
            unreachable!("BUG: wasm32 dispatches nothing, so it mints no ticket");
        }
        #[cfg(not(target_arch = "wasm32"))]
        loop {
            let answer = self
                .running
                .as_ref()
                .expect("BUG: a ticket comes from a running worker")
                .answers
                .recv()
                .expect("BUG: a worker answers every job it took before it ends");
            self.in_flight = self.in_flight.saturating_sub(1);
            if answer.ticket < ticket.0 {
                discard(answer);
                continue;
            }
            assert!(
                answer.ticket == ticket.0,
                "BUG: answers arrive in dispatch order, so none passes the ticket awaited"
            );
            if answer.outcome.is_ok() {
                self.recorded = self.recorded.saturating_add(1);
            }
            return answer.outcome;
        }
    }

    /// Waits for every answer no join took, and discards them: called as a
    /// frame begins dispatching, when every dispatch in flight belongs to a
    /// frame that unwound before its joins.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "wasm32 runs no worker; the native build reads and writes the state"
        )
    )]
    pub(crate) fn discard_unjoined(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        while self.in_flight > 0 {
            let Some(answer) = self
                .running
                .as_ref()
                .and_then(|running| running.answers.recv().ok())
            else {
                self.in_flight = 0;
                return;
            };
            self.in_flight -= 1;
            discard(answer);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start(&mut self, device: &wgpu::Device) -> Option<&Running<J>> {
        if !self.started {
            self.started = true;
            let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
            if cores > 1 {
                self.running = spawn(device.clone());
            }
        }
        self.running.as_ref()
    }
}

/// Drops an answer no join takes: its buffer was never placed in a
/// submission, so its work is dropped with it, and a caught panic nobody
/// resumes is discarded (ADR-0281).
#[cfg(not(target_arch = "wasm32"))]
fn discard<J>(answer: Answer<J>) {
    if let Err(caught) = answer.outcome {
        flui_foundation::panic::discard_payload(caught.into_payload());
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn<J: SideRecording>(device: wgpu::Device) -> Option<Running<J>> {
    let (jobs, queue) = mpsc::sync_channel::<Job<J>>(CAPACITY);
    // An answer is sent only for a job taken from a queue of `CAPACITY`, and
    // the owner joins before it dispatches past that, so a send never waits.
    let (answer, answers) = mpsc::sync_channel::<Answer<J>>(CAPACITY);
    let stopping = Arc::new(AtomicBool::new(false));
    let worker_stopping = Arc::clone(&stopping);
    // The worker lives for one painter, whose frame dispatches here.
    let caller = EngineCaller::current();
    std::thread::Builder::new()
        .name("flui-encode".to_owned())
        .spawn(move || {
            let _engine = caller.map_or_else(EngineCall::unmarked, EngineCaller::enter);
            serve(&device, &queue, &answer, &worker_stopping);
        })
        .ok()
        .map(|thread| Running {
            jobs: Some(jobs),
            answers,
            stopping,
            thread: Some(thread),
        })
}

#[cfg(not(target_arch = "wasm32"))]
fn serve<J: SideRecording>(
    device: &wgpu::Device,
    queue: &mpsc::Receiver<Job<J>>,
    answer: &mpsc::SyncSender<Answer<J>>,
    stopping: &AtomicBool,
) {
    while let Ok(Job {
        ticket,
        mut recording,
    }) = queue.recv()
    {
        if stopping.load(Ordering::Acquire) {
            return;
        }
        let outcome = flui_foundation::panic::catch(move || {
            let mut encoder = FrameEncoder::new(device, Some(WORKER_ENCODER_LABEL));
            recording.record(device, &mut encoder);
            let work = encoder.work();
            JoinedRecording {
                recording,
                commands: encoder.finish(),
                work,
            }
        });
        if answer.send(Answer { ticket, outcome }).is_err() {
            return;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<J> Drop for Running<J> {
    fn drop(&mut self) {
        // Signal the worker to abandon queued jobs after the one in progress.
        self.stopping.store(true, Ordering::Release);
        self.jobs = None;
        if let Some(thread) = self.thread.take()
            && let Err(payload) = thread.join()
        {
            flui_foundation::panic::discard_payload(payload);
        }
    }
}

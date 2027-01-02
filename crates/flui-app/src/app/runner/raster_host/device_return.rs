//! The return of a GPU device whose rebuilds the executor gave up (ADR-0602).
//!
//! The backend whose rebuilds exhausted the backoff may be the cause, so a try
//! does not rebuild on the context's instance: it runs ADR-0244's probe again
//! in fresh instances. The driver is asked on a worker, so the owner waits for
//! no device request; the surface that tells which adapters present to a window
//! is made here, on the owner. The device it answers is sent in a
//! `RetryDevice`: the executor adopts it and drops every window surface, which
//! was made on the old instance, and the windows' next surfaces are made with
//! the probe's factory.
//!
//! [`DeviceReturn`] decides when: a growing delay that ends, and at once on an
//! act of the user. Its next deadline is served by a window's own frame, so
//! nothing is tried while no window is seen.

use std::{sync::Arc, time::Duration};

use web_time::Instant;

use flui_engine::{
    Error as EngineError,
    device::{
        DeviceHealth, DeviceProbe, DriverAnswer, DriverStep, ProbeWorker, SurfaceStep, WorkerRun,
    },
    executor::{RasterCommand, RasterSendError, SendOutcome},
};
use flui_foundation::{PresentationAddress, panic::FirstPanic};

use super::{PlacedExecutor, RasterFactory};

/// The wait before each try by the clock, from the give-up or the last failed
/// answer. After the last one only an act of the user or the application tries.
const DELAYS: [Duration; 7] = [
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(32),
    Duration::from_secs(64),
    Duration::from_secs(128),
    Duration::from_secs(256),
];

/// How long after a failed answer an act of the user waits, so that tapping a
/// dead screen is not a loop.
const ACT_PAUSE: Duration = Duration::from_secs(2);

/// How long a device that came back renders before its return is forgotten and
/// a later give-up has every try again.
const FORGIVEN_AFTER: Duration = Duration::from_mins(5);

/// The workers a driver may leave hanging at one time. A try that would add
/// another fails without asking.
const HANGING_WORKERS: usize = 3;

/// Whether the system gives a window to one producer at a time, so the
/// given-up device's surface goes before another is made over the window.
const ONE_PRODUCER: bool = cfg!(target_os = "android");

/// When the host tries for a new device, and the try under way: one record for
/// every window of the context.
#[derive(Debug, Default)]
pub(super) struct DeviceReturn {
    /// What the executor's record said last: set from the give-up until the
    /// device renders or is rebuilt again.
    given_up: Option<GivenUp>,
    /// The tries by the clock used since the last device that rendered for
    /// [`FORGIVEN_AFTER`].
    used: usize,
    /// Since when the device renders.
    healthy_since: Option<Instant>,
    /// The `RetryDevice` commands sent: while the executor served fewer, a
    /// device is on its way to it.
    sent: u64,
    /// Every window is to be asked for a frame ([`DeviceReturn::take_news`]).
    news: bool,
    /// Workers no longer waited for that may still ask the driver.
    hanging: Vec<WorkerRun>,
}

/// The waits and the try of one give-up.
#[derive(Debug)]
struct GivenUp {
    /// The next try by the clock; `None` once they are spent.
    next: Option<Instant>,
    /// Before this instant an act waits.
    acts_from: Instant,
    /// The user acted since the last try began.
    act: bool,
    /// The windows whose application asked and has no answer yet.
    asked: Vec<PresentationAddress>,
    /// The windows whose application asked and is to be told that the device
    /// stays given up.
    refused: Vec<PresentationAddress>,
    attempt: Attempt,
}

/// Where the try under way stands.
#[derive(Debug)]
enum Attempt {
    /// None is under way.
    Waiting,
    /// The driver is asked; past `until` it is not waited for.
    Driver { worker: ProbeWorker, until: Instant },
    /// The driver listed adapters, and a window that gives a surface tells
    /// which of them present.
    Surface(SurfaceStep),
    /// A device was sent; the executor adopts it on its next turn.
    Sent,
}

/// What the owner lends the record for one turn.
pub(super) struct Turn<'a, F> {
    pub(super) factory: &'a RasterFactory,
    pub(super) placed: &'a mut PlacedExecutor,
    pub(super) now: Instant,
    /// Sends a command, making room in a full queue.
    pub(super) send: F,
}

impl DeviceReturn {
    /// Follow the executor's record: a give-up starts the waits, and a device
    /// that renders or is rebuilt again ends them.
    pub(super) fn observe(&mut self, health: DeviceHealth, now: Instant) {
        if let DeviceHealth::Healthy = health {
            self.leave();
            let since = *self.healthy_since.get_or_insert(now);
            self.forgive(since, now);
            return;
        }
        if let Some(since) = self.healthy_since.take() {
            self.forgive(since, now);
        }
        if !matches!(health, DeviceHealth::GivenUp { .. }) {
            self.leave();
        } else if self.given_up.is_none() {
            self.news = true;
            // What ended while a device rendered says nothing of this one.
            self.hanging.retain(|run| !run.has_ended());
            self.given_up = Some(GivenUp {
                next: next_try(self.used, now),
                acts_from: now,
                act: false,
                asked: Vec::new(),
                refused: Vec::new(),
                attempt: Attempt::Waiting,
            });
        }
    }

    fn forgive(&mut self, since: Instant, now: Instant) {
        if now.saturating_duration_since(since) >= FORGIVEN_AFTER {
            self.used = 0;
        }
    }

    /// The device is no longer given up: a try under way answers nobody.
    fn leave(&mut self) {
        let Some(waits) = self.given_up.take() else {
            return;
        };
        self.news = true;
        if let Attempt::Driver { worker, .. } = waits.attempt {
            self.hanging.push(worker.abandon());
        }
    }

    /// The user did something that calls for a try. One during a try asks for
    /// the next, should this one come to nothing.
    pub(super) fn act(&mut self) {
        if let Some(waits) = &mut self.given_up {
            waits.act = true;
        }
    }

    /// `address`'s application asks for a try, without the pause of an act; a
    /// try under way is its answer.
    pub(super) fn ask(&mut self, address: PresentationAddress) {
        if let Some(waits) = &mut self.given_up
            && !waits.asked.contains(&address)
            && !waits.refused.contains(&address)
        {
            waits.asked.push(address);
        }
    }

    /// Whether the device stays given up after the try `address`'s application
    /// asked for, told once.
    pub(super) fn take_refusal(&mut self, address: PresentationAddress) -> bool {
        self.given_up.as_mut().is_some_and(|waits| {
            let found = waits.refused.iter().position(|told| *told == address);
            found.map(|at| waits.refused.swap_remove(at)).is_some()
        })
    }

    /// Whether a worker no longer waited for has ended: the driver answers
    /// again.
    pub(super) fn a_hung_worker_ended(&self) -> bool {
        self.hanging.iter().any(WorkerRun::has_ended)
    }

    /// Whether every window is to be asked for a frame since this was last
    /// asked, whichever window's frame moved the return on: the device was
    /// given up or is given up no longer, or an application's request failed.
    /// Told once.
    pub(super) fn take_news(&mut self) -> bool {
        std::mem::take(&mut self.news)
    }

    /// When a frame of `address`'s window next has something to do for the
    /// return, `now` for at once; `None` while only the executor, an act or
    /// the application moves it.
    pub(super) fn deadline(
        &self,
        placed: &PlacedExecutor,
        address: PresentationAddress,
        now: Instant,
    ) -> Option<Instant> {
        let Some(waits) = &self.given_up else {
            // The waits start at the frame that sees the give-up.
            return matches!(placed.sender.device().health, DeviceHealth::GivenUp { .. })
                .then_some(now);
        };
        if waits.refused.contains(&address) {
            return Some(now);
        }
        let act = waits.act.then_some(waits.acts_from);
        match &waits.attempt {
            Attempt::Driver { worker, .. } if worker.has_ended() => Some(now),
            Attempt::Driver { until, .. } => Some(*until),
            Attempt::Surface(_) => act,
            Attempt::Sent => (placed.sender.device().retries.served >= self.sent).then_some(now),
            Attempt::Waiting if !waits.asked.is_empty() => Some(now),
            Attempt::Waiting => {
                let answers_again = self.a_hung_worker_ended();
                let clock = waits.next.map(|next| {
                    if answers_again {
                        next.min(waits.acts_from)
                    } else {
                        next
                    }
                });
                clock.into_iter().chain(act).min()
            }
        }
    }

    /// Take the answer that came, move the try on, and start the one that is
    /// due. A panic of the platform's or the driver's code on the way is a
    /// failed try, and goes on to the caller.
    pub(super) fn turn<F>(&mut self, mut turn: Turn<'_, F>)
    where
        F: FnMut(&mut PlacedExecutor, RasterCommand) -> Result<SendOutcome, RasterSendError>,
    {
        let Some(waits) = &mut self.given_up else {
            return;
        };
        let attempt = std::mem::replace(&mut waits.attempt, Attempt::Waiting);
        let came = match attempt {
            Attempt::Waiting => return self.start_due(&turn),
            Attempt::Sent => {
                // One reading: the health belongs to the count beside it.
                let device = turn.placed.sender.device();
                if device.retries.served < self.sent {
                    waits.attempt = Attempt::Sent;
                    return;
                }
                if !matches!(device.health, DeviceHealth::GivenUp { .. }) {
                    // Adopted since this turn began.
                    return self.observe(device.health, turn.now);
                }
                // Served and still given up: its adoption panicked.
                Err(RestoreFailure::NotAdopted)
            }
            Attempt::Surface(step) => {
                // The act that asked for this step is answered by it.
                waits.act = false;
                Ok(DriverAnswer::Adapters(step))
            }
            Attempt::Driver { mut worker, until } => {
                let mut caught = FirstPanic::new();
                match caught.contain(|| worker.try_answer()) {
                    Some(Some(answer)) => answer.map_err(RestoreFailure::NoDevice),
                    Some(None) if turn.now < until => {
                        waits.attempt = Attempt::Driver { worker, until };
                        return;
                    }
                    Some(None) => {
                        self.hanging.push(worker.abandon());
                        Err(RestoreFailure::Late)
                    }
                    None => Err(RestoreFailure::Panicked(caught)),
                }
            }
        };
        let now = turn.now;
        self.settle(now, || {
            came.and_then(|answer| match answer {
                DriverAnswer::Device(device) => turn.send(device.into_probe()),
                DriverAnswer::Adapters(step) => turn.present(step),
            })
        });
    }

    /// Record where `step`, run on the owner, brought the try; one that
    /// panicked failed, and its panic is resumed once that is recorded.
    fn settle(&mut self, now: Instant, step: impl FnOnce() -> Result<Attempt, RestoreFailure>) {
        let mut caught = FirstPanic::new();
        match caught.contain(step) {
            Some(Ok(attempt)) => {
                if matches!(attempt, Attempt::Sent) {
                    self.sent += 1;
                }
                if let Some(waits) = &mut self.given_up {
                    waits.attempt = attempt;
                }
            }
            Some(Err(restore_failure)) => self.failed(restore_failure, now),
            None => {
                caught.contain(|| self.failed(RestoreFailure::OwnerStep, now));
            }
        }
        caught.resume();
    }

    /// Start the try that is due: the application's, an act's past its pause,
    /// or the clock's, which a worker that ended brings forward.
    fn start_due<F>(&mut self, turn: &Turn<'_, F>) {
        let hung = self.hanging.len();
        self.hanging.retain(|run| !run.has_ended());
        let answers_again = self.hanging.len() < hung;
        let Some(waits) = &mut self.given_up else {
            return;
        };
        if answers_again && let Some(next) = &mut waits.next {
            *next = (*next).min(waits.acts_from);
        }
        let now = turn.now;
        let timed = waits.next.is_some_and(|next| now >= next);
        if waits.asked.is_empty() && !timed && !(waits.act && now >= waits.acts_from) {
            return;
        }
        if timed {
            self.used += 1;
        }
        waits.act = false;
        let held = self.hanging.len();
        self.settle(now, || {
            if held >= HANGING_WORKERS {
                return Err(RestoreFailure::Hanging);
            }
            first_step(turn.factory, &turn.placed.redraws)
                .map(|worker| driver(worker, now))
                .map_err(RestoreFailure::NoDevice)
        });
    }

    /// The try came to nothing: the next delay runs from here, and so does an
    /// act's pause.
    fn failed(&mut self, restore_failure: RestoreFailure, now: Instant) {
        let used = self.used;
        let Some(waits) = &mut self.given_up else {
            return;
        };
        waits.attempt = Attempt::Waiting;
        waits.next = next_try(used, now);
        waits.acts_from = now + ACT_PAUSE;
        let asked = std::mem::take(&mut waits.asked);
        let told = !asked.is_empty();
        waits.refused.extend(asked);
        self.news |= told;
        restore_failure.log(told);
    }
}

/// The next try by the clock after `used` of them, counted from `now`.
fn next_try(used: usize, now: Instant) -> Option<Instant> {
    DELAYS.get(used).map(|delay| now + *delay)
}

fn driver(worker: ProbeWorker, now: Instant) -> Attempt {
    Attempt::Driver {
        worker,
        until: now + DriverStep::DEADLINE,
    }
}

impl<F> Turn<'_, F>
where
    F: FnMut(&mut PlacedExecutor, RasterCommand) -> Result<SendOutcome, RasterSendError>,
{
    /// Send the probed device for the executor to adopt. From here on the
    /// windows' surfaces are made with the probe's factory.
    fn send(&mut self, probe: DeviceProbe) -> Result<Attempt, RestoreFailure> {
        let DeviceProbe {
            device, factory, ..
        } = probe;
        (self.send)(self.placed, RasterCommand::RetryDevice { device })
            .map_err(RestoreFailure::Refused)?;
        self.placed.surfaces = factory;
        Ok(Attempt::Sent)
    }

    /// Ask a window that gives a surface which adapters present to it, and the
    /// driver for a device on them; with no such window the step waits. A
    /// window that is going away gives none, and the next is asked.
    fn present(&mut self, mut step: SurfaceStep) -> Result<Attempt, RestoreFailure> {
        let windows: Vec<_> = self
            .placed
            .slots
            .values()
            .filter(|slot| slot.available)
            .map(|slot| (slot.slot, Arc::clone(&slot.surface_target)))
            .collect();
        for (slot, window) in windows {
            if ONE_PRODUCER {
                (self.send)(self.placed, RasterCommand::Release { slot })
                    .map_err(RestoreFailure::Refused)?;
                self.placed.turn_executor();
            }
            step = match step.over(&window) {
                Ok(next) => {
                    return next
                        .run_on_worker(wake_of(&self.placed.redraws))
                        .map(|worker| driver(worker, self.now))
                        .map_err(RestoreFailure::NoDevice);
                }
                Err(step) => step,
            };
        }
        Ok(Attempt::Surface(step))
    }
}

/// Why a try came to nothing.
#[derive(Debug)]
enum RestoreFailure {
    /// No backend gave a device, or the system gave no thread to ask on.
    NoDevice(EngineError),
    /// The driver did not answer in time.
    Late,
    /// Too many workers still wait for the driver.
    Hanging,
    /// A panic on the worker, kept for the log.
    Panicked(FirstPanic),
    /// The executor took no device.
    Refused(RasterSendError),
    /// The platform's or the driver's code panicked in the step the owner runs.
    OwnerStep,
    /// The device sent was not adopted.
    NotAdopted,
}

impl RestoreFailure {
    /// Log it: a warning when an application asked, and at `debug` for a try
    /// nobody asked for.
    fn log(self, asked: bool) {
        let why = match self {
            Self::NoDevice(error) => error.to_string(),
            Self::Late => "the driver did not answer in time".to_owned(),
            Self::Hanging => "the driver still holds earlier tries".to_owned(),
            Self::Panicked(caught) => {
                let text = caught
                    .into_caught()
                    .and_then(|caught| caught.text().map(str::to_owned))
                    .unwrap_or_default();
                format!("asking the driver panicked: {text}")
            }
            Self::Refused(error) => error.to_string(),
            Self::OwnerStep => "the owner's step of the try panicked".to_owned(),
            Self::NotAdopted => "the executor did not adopt the device".to_owned(),
        };
        if asked {
            tracing::warn!(%why, "raster host: no GPU device answered the retry");
        } else {
            tracing::debug!(%why, "raster host: no GPU device came back");
        }
    }
}

/// What a worker calls once it is done: every window is asked for a frame,
/// whose turn takes the answer.
fn wake_of(redraws: &super::Redraws) -> Arc<dyn Fn() + Send + Sync> {
    let redraws = redraws.clone();
    Arc::new(move || redraws.wake())
}

/// The first step of ADR-0244's probe on the backend `factory` places the
/// executor on, on a worker: the platform's GPU, or wgpu's no-op backend for a
/// stand-in.
fn first_step(
    factory: &RasterFactory,
    redraws: &super::Redraws,
) -> Result<ProbeWorker, EngineError> {
    match factory {
        RasterFactory::Gpu => {
            let display = super::super::host::with_owner_platform(
                flui_native::OwnerPlatform::display_connection,
            )
            .ok_or_else(|| super::refused("no platform owns this thread"))?;
            flui_engine::GpuContext::probe_in_steps(display).run_on_worker(wake_of(redraws))
        }
        #[cfg(all(
            feature = "testing",
            not(any(target_os = "android", target_os = "ios"))
        ))]
        RasterFactory::StandIn(_) => ProbeWorker::scripted(wake_of(redraws), || {
            Ok(flui_engine::testing::noop_driver_device(Arc::new(
                flui_engine::testing::FakeDisplay,
            )))
        }),
        #[cfg(all(test, feature = "testing"))]
        RasterFactory::Scripted(slots) => {
            let answer = slots.probe();
            ProbeWorker::scripted(wake_of(redraws), move || answer.answer())
        }
    }
}

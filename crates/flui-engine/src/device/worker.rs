//! A device request answered on a worker of its own, so the thread the
//! executor turns on is not blocked while the driver answers it (ADR-0305
//! §8). wasm32 has no thread to ask on: the web retires its executor and
//! awaits a new context instead.

use std::sync::mpsc;

use flui_foundation::panic::{CaughtPanic, FirstPanic};

use crate::{
    device::request::{DeviceRequestId, DeviceWaker},
    error::{Error, Result},
};

/// What the worker hands back: the request's answer, or the payload of a
/// panic in it (wgpu's error handler, a `tracing` subscriber) with where it
/// was raised.
type Answer<T> = Result<Result<T>, CaughtPanic>;

/// One device request under way on its worker, and the ticket the executor
/// started it under.
///
/// Dropped before its answer is taken (the executor stopped waiting for it,
/// or the context retired), it waits for nothing: an answer still to come is
/// dropped on the worker once it finds nobody to take it, and one already
/// handed over is dropped with the request, on the thread that drops it, so a
/// retiring owner is never held for the driver.
pub(crate) struct DeviceWorker<T> {
    request_id: DeviceRequestId,
    answer: mpsc::Receiver<Answer<T>>,
    /// An answer a test waited for, kept for [`Self::try_answer`].
    #[cfg(test)]
    waited: Option<Answer<T>>,
}

impl<T: Send + 'static> DeviceWorker<T> {
    /// Run `request` on its own thread under `ticket`, then call `answered`.
    ///
    /// # Errors
    /// The operating system refused the thread; nothing was asked.
    pub(crate) fn start(
        request_id: DeviceRequestId,
        waker: DeviceWaker,
        request: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<Self> {
        let (hand_over, answer) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("flui-device-request".to_owned())
            .spawn(move || {
                let mut caught = FirstPanic::new();
                let asked = caught.contain(request);
                let answer: Answer<T> = asked.ok_or_else(|| {
                    caught
                        .into_caught()
                        .expect("BUG: a contained request that returned nothing panicked")
                });
                // The receiver is gone only when nobody waits for this
                // request any more: its device goes with this thread.
                if let Err(mpsc::SendError(Err(caught))) = hand_over.send(answer) {
                    drop(caught);
                }
                waker.wake();
            })
            .map_err(Error::device_creation)?;
        Ok(Self {
            request_id,
            answer,
            #[cfg(test)]
            waited: None,
        })
    }

    /// Wait until the worker answered, so the next turn installs its device.
    #[cfg(test)]
    pub(crate) fn wait(&mut self) {
        if self.waited.is_none() {
            self.waited = self.answer.recv().ok();
        }
    }

    /// The request ID the executor started this request under.
    pub(crate) const fn request_id(&self) -> DeviceRequestId {
        self.request_id
    }

    /// The request's answer, once the worker gave it; `None` while it is
    /// still asking. A panic in the request resumes here, on the executor's
    /// thread, which counts it as a failed attempt.
    #[cfg_attr(
        not(test),
        expect(
            clippy::needless_pass_by_ref_mut,
            reason = "test builds drain `self.waited` before polling the channel"
        )
    )]
    pub(crate) fn try_answer(&mut self) -> Option<Result<T>> {
        #[cfg(test)]
        let received = match self.waited.take() {
            Some(waited) => Ok(waited),
            None => self.answer.try_recv(),
        };
        #[cfg(not(test))]
        let received = self.answer.try_recv();
        match received {
            Ok(Ok(answer)) => Some(answer),
            Ok(Err(caught)) => caught.raise(),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                unreachable!("BUG: a device worker hands its answer over before it ends")
            }
        }
    }
}

impl<T> Drop for DeviceWorker<T> {
    fn drop(&mut self) {
        // A panic handed over and never taken is discarded, not resumed: the
        // executor stopped waiting for this request.
        #[cfg(test)]
        if let Some(Err(caught)) = self.waited.take() {
            drop(caught);
        }
        if let Ok(Err(caught)) = self.answer.try_recv() {
            drop(caught);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroU64,
        sync::{Arc, mpsc},
        time::Duration,
    };

    use flui_foundation::panic::FirstPanic;

    use super::DeviceWorker;
    use crate::{
        device::request::{DeviceRequestId, DeviceWaker},
        error::Error,
    };

    fn ticket() -> DeviceRequestId {
        DeviceRequestId::new(NonZeroU64::MIN)
    }

    /// A wake that reports on a channel, and the channel.
    fn answered() -> (DeviceWaker, mpsc::Receiver<()>) {
        let (woke, woken) = mpsc::channel();
        (
            DeviceWaker::new(Arc::new(move || {
                let _ = woke.send(());
            })),
            woken,
        )
    }

    /// A request answers on its worker and wakes the executor; a panic in it
    /// resumes on the thread that takes the answer, so the executor counts
    /// it as a failed attempt; an error is the attempt's failure.
    ///
    /// Red-check: drop the payload on the worker instead of handing it over
    /// and the panic never reaches the taker.
    /// ```diff
    /// src/device/worker.rs
    /// -                if let Err(mpsc::SendError(Err(caught))) = hand_over.send(answer) {
    /// -                    drop(caught);
    /// -                }
    /// +                if answer.is_ok() {
    /// +                    let _ = hand_over.send(answer);
    /// +                }
    /// ```
    #[test]
    fn a_worker_hands_over_its_answer_or_its_panic_and_wakes_the_executor() {
        let (wake, woken) = answered();
        let mut worker = DeviceWorker::start(ticket(), wake, || Ok(7_u32)).expect("a worker");
        woken
            .recv_timeout(Duration::from_secs(10))
            .expect("the answer wakes the executor");
        assert_eq!(worker.request_id(), ticket());
        assert!(matches!(worker.try_answer(), Some(Ok(7))));

        let (wake, woken) = answered();
        let mut worker = DeviceWorker::<u32>::start(ticket(), wake, || Err(Error::DeviceLost))
            .expect("a worker");
        woken.recv_timeout(Duration::from_secs(10)).expect("woken");
        assert!(matches!(worker.try_answer(), Some(Err(Error::DeviceLost))));

        let (wake, woken) = answered();
        let mut worker =
            DeviceWorker::<u32>::start(ticket(), wake, || panic!("the driver's request panicked"))
                .expect("a worker");
        woken.recv_timeout(Duration::from_secs(10)).expect("woken");
        let mut caught = FirstPanic::new();
        assert!(caught.contain(|| worker.try_answer()).is_none());
        let payload = caught.into_payload().expect("the panic is resumed here");
        assert_eq!(
            flui_foundation::panic::payload_text(&*payload),
            Some("the driver's request panicked")
        );
        flui_foundation::panic::discard_payload(payload);
    }

    /// A request dropped before it answered holds nobody: the drop returns at
    /// once, and the worker's late answer is dropped with it.
    ///
    /// Red-check: wait for the worker's answer in `Drop` and the drop waits for the
    /// driver.
    /// ```diff
    /// src/device/worker.rs
    /// -        if let Ok(Err(caught)) = self.answer.try_recv() {
    /// +        if let Ok(Err(caught)) = self.answer.recv() {
    /// ```
    #[test]
    fn a_request_nobody_waits_for_holds_nobody() {
        let (wake, woken) = answered();
        let (release, released) = mpsc::channel::<()>();
        let mut worker = DeviceWorker::start(ticket(), wake, move || {
            let _ = released.recv();
            Ok(1_u32)
        })
        .expect("a worker");
        assert!(worker.try_answer().is_none(), "the driver has not answered");
        let (dropped, has_dropped) = mpsc::channel();
        let dropping = std::thread::spawn(move || {
            drop(worker);
            let _ = dropped.send(());
        });
        has_dropped
            .recv_timeout(Duration::from_secs(10))
            .expect("the drop waits for no driver");
        release.send(()).expect("the worker still runs");
        woken
            .recv_timeout(Duration::from_secs(10))
            .expect("the worker ends with its wake");
        dropping.join().expect("the drop returned");
    }
}

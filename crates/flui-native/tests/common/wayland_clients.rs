//! Clients of a compositor the harness started, each a Wayland platform of
//! its own on the calling thread with one window: what the selection
//! harnesses (`wayland_clipboard`, `wayland_primary_selection`) drive.

use flui_foundation::sync::CrossThreadMutex;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_native::testing::wayland::{present, run_for};
use flui_native::{HostWindow, Platform as _, WaylandPlatform};
use flui_platform::capability::{
    Completion, CompletionSource, OwnerJob, OwnerPoster, OwnerScope, PendingCompletions, Resolver,
};
use flui_platform::{ClipboardRead, WindowOptions};
use flui_testing::window_handler::RecordingWindowHandler;

/// How long a step may take before the case fails.
pub(crate) const STEP: Duration = Duration::from_secs(10);

/// The completions a read answers through, settled by hand on the thread
/// that made them, as an application's runtime settles them.
pub(crate) struct Answers {
    queue: Arc<CrossThreadMutex<Vec<OwnerJob>>>,
    pending: PendingCompletions,
    source: CompletionSource,
}

impl Answers {
    fn new() -> Self {
        let queue = Arc::new(CrossThreadMutex::new(Vec::new()));
        let sink = Arc::clone(&queue);
        let poster = OwnerPoster::new(move |job| {
            sink.lock().push(job);
            Ok(())
        });
        let pending = PendingCompletions::new();
        Self {
            queue,
            source: CompletionSource::new(poster, pending.clone()),
            pending,
        }
    }

    /// Settle what the resolvers answered since the last call.
    fn settle(&self) {
        let jobs = std::mem::take(&mut *self.queue.lock());
        let scope = OwnerScope::new(&self.pending);
        for job in jobs {
            job.run(&scope);
        }
    }
}

/// A client: a platform of its own on the calling thread, with one window.
pub(crate) struct Client {
    pub(crate) platform: Rc<WaylandPlatform>,
    pub(crate) window: Rc<dyn HostWindow>,
    /// What its window heard.
    pub(crate) handler: Rc<RecordingWindowHandler>,
    answers: Answers,
}

impl Client {
    /// Connect and open a window, which the compositor shows over every
    /// other and gives the keyboard.
    pub(crate) fn open(title: &str) -> Self {
        let platform =
            Rc::new(WaylandPlatform::try_new().expect("the harness's compositor answers"));
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(
                WindowOptions::default().title(title),
                Rc::clone(&handler) as _,
            )
            .expect("a Wayland window opens");
        let client = Self {
            platform,
            window,
            handler,
            answers: Answers::new(),
        };
        client.until("its window to have the keyboard", || {
            let state = client.window.state();
            state.visible && state.focus.is_focused()
        });
        client
    }

    /// One turn of the loop, drawing a frame the window asks for.
    pub(crate) fn turn(&self) {
        run_for(&self.platform, Duration::from_millis(10)).expect("the loop turns");
        self.window
            .surface_target()
            .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
        let _ = present(self.window.as_ref());
        self.answers.settle();
    }

    /// Turn until `done` holds, bounded at [`STEP`].
    pub(crate) fn until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + STEP;
        loop {
            self.turn();
            if done() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the window heard {:?}",
                self.handler.inputs()
            );
        }
    }

    /// Start a read with `start`, turning the loop until it answers.
    pub(crate) fn read(&self, start: impl FnOnce(Resolver<ClipboardRead>)) -> Option<Arc<str>> {
        self.answer("the read", start)
            .expect("the Wayland read succeeds")
    }

    /// Start a request with `start`, turning the loop until it answers
    /// `what`.
    pub(crate) fn answer<T: 'static>(&self, what: &str, start: impl FnOnce(Resolver<T>)) -> T {
        let (mut completion, resolver): (Completion<T>, _) = self.answers.source.pending::<T>();
        start(resolver);
        let deadline = Instant::now() + STEP;
        loop {
            self.turn();
            if let Some(outcome) = completion.poll() {
                return outcome.unwrap_or_else(|_| panic!("{what} is answered, not abandoned"));
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
        }
    }

    /// Start `count` reads with `start`, every one before the loop turns
    /// again, and turn until each has ended: how many were answered with
    /// something `expected` takes, and how many were refused as unavailable.
    pub(crate) fn reads_at_once<T: std::fmt::Debug + 'static>(
        &self,
        count: usize,
        expected: impl Fn(&T) -> bool,
        start: impl Fn(Resolver<Result<Option<T>, flui_platform::ClipboardError>>),
    ) -> (usize, usize) {
        let mut pending: Vec<_> = (0..count)
            .map(|_| {
                let (completion, resolver) = self.answers.source.pending();
                start(resolver);
                completion
            })
            .collect();
        let (mut answered, mut refused) = (0, 0);
        let deadline = Instant::now() + STEP;
        while !pending.is_empty() {
            self.turn();
            pending.retain_mut(|completion| {
                let Some(outcome) = completion.poll() else {
                    return true;
                };
                match outcome.expect("the read is answered, not abandoned") {
                    Ok(Some(read)) if expected(&read) => answered += 1,
                    Err(flui_platform::ClipboardError::Unavailable) => refused += 1,
                    other => panic!("a read ended with {other:?}"),
                }
                false
            });
            assert!(Instant::now() < deadline, "timed out waiting for the reads");
        }
        (answered, refused)
    }
}

//! The headless target: the app's view in a `flui-testing` headless host, its agent served in
//! process, the conversation the same lines a socket carries (ADR-0238 §8).
//!
//! The host lives on a thread of its own, the app's "process": the driver stays `Send` while the
//! host, which is not, never leaves its thread. Time is virtual. The host runs no frame by
//! itself: while a call waits for its answer, the driver asks for one frame at a time, each
//! advancing the host's clock by one frame ([`FRAME`] unless the launch names its period), and polls the conversation after it at the matching
//! virtual instant. A call's budget is counted in that time, so a wait that the app answers after
//! twenty frames answers after twenty frames on every run, and a call nobody answers fails after
//! the same number of frames on every host.
//!
//! The headless app behaves as a native one does at its edges:
//!
//! - a failure in a frame (a handler that panicked) does not end the app: it is told in the window's
//!   log, and the next frame runs, as a runner logs it and goes on (`docs/PANIC-POLICY.md`);
//! - the app is its primary window: when that closes, whatever else the app opened, it exits with the
//!   frame that closed it and the code 0. What its agent had not written goes with it, and the call
//!   waiting, and every later one, fails as the app's process gone;
//! - a panic outside a frame (in the root's construction, in the agent's service) or in the turn
//!   that closed the primary window (a `dispose`) ends the app the same way, naming the panic, with the
//!   code 101 a process ends with.

use flui_foundation::panic::catch;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use flui_protocol::events::Event;
use flui_protocol::framing::Frame;
use flui_protocol::session::{AppDescription, ClientRole, HelloReply};
use flui_testing::agent_service::{HeadlessAgentService, HeadlessConversation};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use web_time::Instant;

use super::{AppFrame, Call, Events, PendingReply, Reply, Requests, Transport};
use crate::error::{Error, Result};
use crate::launch::HeadlessLaunch;

/// How far the host's clock moves per frame the driver asks for when the launch names no frame
/// period: 60 Hz, as a headless test pumps.
pub(crate) const FRAME: Duration = Duration::from_millis(16);

/// Frames run after the root is attached and before the first call: one builds and lays out the
/// view, the next collects the semantics its agent asked for.
const STARTUP_FRAMES: u32 = 2;

/// What the driver asks of the app's thread.
enum ToApp {
    /// A line the driver wrote.
    Line(Vec<u8>),
    /// Run `frames` frames (none: drain what the owner holds at the same instant), poll the
    /// conversation, and answer [`FromApp::Ran`].
    Run { frames: u32 },
}

/// What the app's thread sends back.
enum FromApp {
    /// A frame the agent wrote.
    Frame(Frame),
    /// The frames asked for ran, and every line they produced was sent before this.
    Ran,
    /// The app ended.
    Ended(End),
}

/// The code a process exits with whose main thread panicked.
const PANICKED: i32 = 101;

/// How the app ended.
#[derive(Debug, Clone)]
struct End {
    why: String,
    /// The code a process that ended so exits with; none where its agent alone went.
    exit: Option<i32>,
}

impl End {
    fn of(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            exit: None,
        }
    }

    fn to_error(&self) -> Error {
        Error::process_gone(self.why.clone(), self.exit)
    }
}

/// The conversation with a headless app.
pub(crate) struct InProcess {
    to_app: Option<Sender<ToApp>>,
    from_app: Receiver<FromApp>,
    thread: Option<JoinHandle<()>>,
    requests: Requests,
    events: Events,
    /// How the app ended, once it did.
    ended: Option<End>,
    /// How far each frame moves the app's clock.
    frame: Duration,
    /// The virtual time the app's frames have advanced since it started serving.
    elapsed: Duration,
}

impl InProcess {
    /// Start `launch`'s app on a thread of its own and greet its agent.
    pub(crate) fn start(launch: HeadlessLaunch) -> Result<(Self, HelloReply)> {
        let token = crate::launch::launch_token()?;
        let (to_app, inbox) = mpsc::channel();
        let (outbox, from_app) = mpsc::channel();
        let app_token = token.clone();
        let frame = launch.frame;
        let thread = thread::Builder::new()
            .name("flui-driver-headless-app".into())
            .spawn(move || run_app(launch, &app_token, &inbox, &outbox))?;
        let mut connection = Self {
            to_app: Some(to_app),
            from_app,
            thread: Some(thread),
            requests: Requests::default(),
            events: Events::default(),
            ended: None,
            frame,
            elapsed: Duration::ZERO,
        };
        connection.send(ToApp::Line(super::hello_line(&token, ClientRole::Driver)?))?;
        let mut hello = None;
        let mut refused = None;
        connection.run(
            0,
            &mut PendingReply::default(),
            |app_frame| match app_frame {
                AppFrame::Hello(reply) => hello = Some(reply),
                AppFrame::Answer(Err(error)) => refused = Some(error),
                AppFrame::Answer(Ok(_))
                | AppFrame::Queued
                | AppFrame::Event(_)
                | AppFrame::Other => {}
            },
        )?;
        if let Some(error) = refused.or_else(|| connection.gone()) {
            return Err(error);
        }
        let hello = *hello.ok_or_else(|| Error::Protocol {
            message: "the headless app's agent did not answer the hello".into(),
        })?;
        connection.requests.greeted(&hello);
        Ok((connection, hello))
    }

    fn send(&mut self, message: ToApp) -> Result<()> {
        if let Some(gone) = self.gone() {
            return Err(gone);
        }
        let sent = self
            .to_app
            .as_ref()
            .is_some_and(|to_app| to_app.send(message).is_ok());
        if sent {
            Ok(())
        } else {
            // The thread is gone: why it went is waiting on the channel, after the lines it sent.
            let end = self
                .from_app
                .try_iter()
                .find_map(|message| match message {
                    FromApp::Ended(end) => Some(end),
                    FromApp::Frame(_) | FromApp::Ran => None,
                })
                .unwrap_or_else(|| End::of("the headless app's thread ended"));
            Err(self.end(end))
        }
    }

    /// Ask for `frames` frames and hand `app_frame` every line until they ran or the app ended,
    /// reading the answer `pending_reply` waits for. Once the app ended, [`Self::ended`] says why:
    /// the lines it sent before are heard first.
    fn run(
        &mut self,
        frames: u32,
        pending_reply: &mut PendingReply,
        mut app_frame: impl FnMut(AppFrame),
    ) -> Result<()> {
        self.send(ToApp::Run { frames })?;
        self.elapsed = self
            .elapsed
            .saturating_add(self.frame.saturating_mul(frames));
        loop {
            match self.from_app.recv() {
                Ok(FromApp::Frame(frame)) => match pending_reply.hear(frame)? {
                    AppFrame::Event(event) => self.events.push(event),
                    other => app_frame(other),
                },
                Ok(FromApp::Ran) => return Ok(()),
                Ok(FromApp::Ended(end)) => {
                    self.end(end);
                    return Ok(());
                }
                Err(_) => {
                    self.end(End::of("the headless app's thread ended"));
                    return Ok(());
                }
            }
        }
    }

    /// The app came to `end`: this call and every later one fail as its process gone.
    fn end(&mut self, end: End) -> Error {
        self.ended.get_or_insert(end).to_error()
    }

    /// The error of an app that ended, when it has.
    fn gone(&self) -> Option<Error> {
        self.ended.as_ref().map(End::to_error)
    }
}

impl Transport for InProcess {
    fn call(&mut self, mut call: Call) -> Result<Reply> {
        let (id, line) = self.requests.line(&call)?;
        let mut queued = call.queued.take();
        let mut pending_reply = PendingReply::answer_to(id);
        self.send(ToApp::Line(line))?;
        let mut waited = Duration::ZERO;
        let mut frames = 0;
        let mut is_withdrawn = false;
        loop {
            let mut answer = None;
            let mut broken = None;
            self.run(frames, &mut pending_reply, |app_frame| match app_frame {
                AppFrame::Answer(outcome) => answer = Some(outcome),
                AppFrame::Queued => {
                    if let Some(queued) = queued.take() {
                        queued.tell();
                    }
                }
                AppFrame::Hello(_) => {
                    broken = Some(Error::Protocol {
                        message: "the app said hello again".into(),
                    });
                }
                AppFrame::Event(_) | AppFrame::Other => {}
            })?;
            if let Some(error) = broken {
                return Err(error);
            }
            // Read by the id it carries: a refusal that answers no request is this one's.
            if let Some(answer) = answer {
                return answer;
            }
            if let Some(End { why, .. }) = &self.ended {
                return Err(super::broken_off(&call, why.clone()));
            }
            if is_withdrawn {
                return Err(super::unanswered(&call));
            }
            if waited >= call.budget || (!call.outlasts_interrupts && call.is_interrupted()) {
                // The agent answers as it hears this, and the turn after hands the answer over.
                self.send(ToApp::Line(super::cancel_line(id)?))
                    .map_err(|why| super::broken_off(&call, why))?;
                is_withdrawn = true;
                frames = 0;
                continue;
            }
            waited += self.frame;
            frames = 1;
        }
    }

    fn ended(&mut self) -> Option<String> {
        self.ended.as_ref().map(|end| end.why.clone())
    }

    fn exit_code(&self) -> Option<i32> {
        self.ended.as_ref()?.exit
    }

    fn take_events(&mut self) -> (Vec<Event>, u64) {
        self.events.take()
    }

    fn keep_events_at_most(&mut self, room: usize) {
        self.events.keep_at_most(room);
    }

    fn clock(&self) -> Duration {
        self.elapsed
    }
}

impl Drop for InProcess {
    fn drop(&mut self) {
        // Closing the channel is the driver leaving: the app drops the conversation, which lets go
        // of the input it injected, runs the frame that delivers the release, and ends.
        drop(self.to_app.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The app's thread: host `launch`'s view, serve its agent, and run what the driver asks until
/// the driver leaves or the app ends.
fn run_app(launch: HeadlessLaunch, token: &str, inbox: &Receiver<ToApp>, outbox: &Sender<FromApp>) {
    let ran = catch(|| serve(launch, token, inbox, outbox));
    let ended = match ran {
        Ok(Ok(())) => return,
        Ok(Err(end)) => end,
        Err(payload) => {
            let why = format!(
                "the headless app panicked: {}",
                payload.text().unwrap_or("a payload that is not text")
            );
            drop(payload);
            End {
                why,
                exit: Some(PANICKED),
            }
        }
    };
    let _ = outbox.send(FromApp::Ended(ended));
}

fn serve(
    launch: HeadlessLaunch,
    token: &str,
    inbox: &Receiver<ToApp>,
    outbox: &Sender<FromApp>,
) -> std::result::Result<(), End> {
    let HeadlessLaunch {
        name,
        width,
        height,
        insets,
        platform,
        reply_timeout,
        frame: period,
        attach,
    } = launch;
    // The app is built with the program that drives it.
    let app = AppDescription::new(name, "headless")
        .with_build(std::env::consts::ARCH, cfg!(debug_assertions));
    let service = HeadlessAgentService::new(token, app, reply_timeout);
    let mut agent = service.dev_agent();
    // A native window offers text input, so a focused field takes a composition's commit here as
    // it does there.
    let window = HeadlessWindow::new(width, height)
        .with_text_input()
        .with_insets(insets)
        .with_platform(platform);
    let mut host = HeadlessHost::new(window).with_dev_agent(&mut agent);
    attach(&host).map_err(End::of)?;
    for _ in 0..STARTUP_FRAMES {
        frame(&mut host, period);
    }
    let start = Instant::now();
    let mut elapsed = Duration::ZERO;
    let mut conversation = service
        .connect(start + elapsed)
        .map_err(|refused| End::of(refused.to_string()))?;
    while let Ok(message) = inbox.recv() {
        let ran = matches!(message, ToApp::Run { .. });
        match message {
            ToApp::Line(line) => {
                conversation.receive(&line, start + elapsed);
                conversation.poll(start + elapsed);
            }
            ToApp::Run { frames } => {
                if frames == 0 {
                    frame(&mut host, Duration::ZERO);
                }
                for _ in 0..frames {
                    elapsed += period;
                    frame(&mut host, period);
                    if host.is_closed(host.primary_window()) {
                        break;
                    }
                    // Each frame's answers are taken at that frame's instant.
                    conversation.poll(start + elapsed);
                }
                if host.is_closed(host.primary_window()) {
                    // The process exits with the frame that closed its window: what the agent had
                    // not written yet goes with it, as with a process that ends.
                    return Err(End {
                        why: "the app's window closed, and the app exited".to_owned(),
                        exit: Some(0),
                    });
                }
                conversation.poll(start + elapsed);
            }
        }
        if !flush(&mut conversation, outbox) {
            break;
        }
        if conversation.is_closed() {
            return Err(End::of("the headless app's agent closed the conversation"));
        }
        if ran && outbox.send(FromApp::Ran).is_err() {
            break;
        }
    }
    // The driver left: the conversation's leases go with it, and the frame after delivers
    // their release before the app ends.
    conversation.peer_closed();
    conversation.poll(start + elapsed);
    drop(conversation);
    frame(&mut host, period);
    Ok(())
}

/// Run one frame `dt` after the last. The app goes on past what failed in it and its window's log
/// tells of it, as a runner's does, unless it was the primary window's end that failed, which ends the
/// app; the panic hook has printed a panic's text.
fn frame(host: &mut HeadlessHost, dt: Duration) {
    let _ = host.pump_past_failures(dt);
}

/// Send every frame the conversation has; whether the driver is still there to take them.
fn flush(conversation: &mut HeadlessConversation, outbox: &Sender<FromApp>) -> bool {
    while let Some(frame) = conversation.transmit() {
        if outbox.send(FromApp::Frame(frame)).is_err() {
            return false;
        }
    }
    true
}

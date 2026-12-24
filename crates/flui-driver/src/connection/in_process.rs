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
//! - a failure a frame contained (a handler that panicked) is contained here too: the headless
//!   host raises it out of its pump, as a test host does, and the app drops it and serves on, as a
//!   runner logs it and goes on (`docs/PANIC-POLICY.md`);
//! - when its window closes, the app exits with the frame that closed it, as a runner whose last
//!   window closed does: what its agent had not written goes with it, and the call waiting, and
//!   every later one, fails as the app's process gone;
//! - a panic outside a frame (in the root's construction, in the agent's service) ends the app
//!   the same way, naming the panic.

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

use super::{Call, Events, Heard, PendingReply, Reply, Requests, Transport};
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
    /// The app ended: why.
    Ended(String),
}

/// The conversation with a headless app.
pub(crate) struct InProcess {
    to_app: Option<Sender<ToApp>>,
    from_app: Receiver<FromApp>,
    thread: Option<JoinHandle<()>>,
    requests: Requests,
    events: Events,
    /// Why the app ended, once it did.
    ended: Option<String>,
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
        connection.run(0, &mut PendingReply::default(), |heard| match heard {
            Heard::Hello(reply) => hello = Some(reply),
            Heard::Answer(Err(error)) => refused = Some(error),
            Heard::Answer(Ok(_)) | Heard::Event(_) | Heard::Other => {}
        })?;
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
        if let Some(why) = &self.ended {
            return Err(Error::process_gone(why.clone(), None));
        }
        let sent = self
            .to_app
            .as_ref()
            .is_some_and(|to_app| to_app.send(message).is_ok());
        if sent {
            Ok(())
        } else {
            // The thread is gone: why it went is waiting on the channel, after the lines it sent.
            let why = self
                .from_app
                .try_iter()
                .find_map(|message| match message {
                    FromApp::Ended(why) => Some(why),
                    FromApp::Frame(_) | FromApp::Ran => None,
                })
                .unwrap_or_else(|| "the headless app's thread ended".to_owned());
            Err(self.end(why))
        }
    }

    /// Ask for `frames` frames and hand `heard` every line until they ran or the app ended,
    /// reading the answer `awaited` waits for. Once the app ended, [`Self::ended`] says why: the
    /// lines it sent before are heard first.
    fn run(
        &mut self,
        frames: u32,
        awaited: &mut PendingReply,
        mut heard: impl FnMut(Heard),
    ) -> Result<()> {
        self.send(ToApp::Run { frames })?;
        self.elapsed = self
            .elapsed
            .saturating_add(self.frame.saturating_mul(frames));
        loop {
            match self.from_app.recv() {
                Ok(FromApp::Frame(frame)) => match awaited.hear(frame)? {
                    Heard::Event(event) => self.events.push(event),
                    other => heard(other),
                },
                Ok(FromApp::Ran) => return Ok(()),
                Ok(FromApp::Ended(why)) => {
                    self.end(why);
                    return Ok(());
                }
                Err(_) => {
                    self.end("the headless app's thread ended".to_owned());
                    return Ok(());
                }
            }
        }
    }

    /// The app ended for `why`: this call and every later one fail as its process gone.
    fn end(&mut self, why: String) -> Error {
        let why = self.ended.get_or_insert(why).clone();
        Error::process_gone(why, None)
    }

    /// The error of an app that ended, when it has.
    fn gone(&self) -> Option<Error> {
        self.ended
            .as_ref()
            .map(|why| Error::process_gone(why.clone(), None))
    }
}

impl Transport for InProcess {
    fn call(&mut self, call: Call) -> Result<Reply> {
        let (id, line) = self.requests.line(&call)?;
        let mut awaited = PendingReply::answer_to(id);
        self.send(ToApp::Line(line))?;
        let mut waited = Duration::ZERO;
        let mut frames = 0;
        let mut is_withdrawn = false;
        loop {
            let mut answer = None;
            let mut broken = None;
            self.run(frames, &mut awaited, |heard| match heard {
                Heard::Answer(outcome) => answer = Some(outcome),
                Heard::Hello(_) => {
                    broken = Some(Error::Protocol {
                        message: "the app said hello again".into(),
                    });
                }
                Heard::Event(_) | Heard::Other => {}
            })?;
            if let Some(error) = broken {
                return Err(error);
            }
            // Read by the id it carries: a refusal that answers no request is this one's.
            if let Some(answer) = answer {
                return answer;
            }
            if let Some(why) = &self.ended {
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
        self.ended.clone()
    }

    fn take_events(&mut self) -> (Vec<Event>, u64) {
        self.events.take()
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
        Ok(Err(why)) => why,
        Err(payload) => {
            let why = format!(
                "the headless app panicked: {}",
                payload.text().unwrap_or("a payload that is not text")
            );
            drop(payload);
            why
        }
    };
    let _ = outbox.send(FromApp::Ended(ended));
}

fn serve(
    launch: HeadlessLaunch,
    token: &str,
    inbox: &Receiver<ToApp>,
    outbox: &Sender<FromApp>,
) -> std::result::Result<(), String> {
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
    let service =
        HeadlessAgentService::new(token, AppDescription::new(name, "headless"), reply_timeout);
    let mut agent = service.dev_agent();
    // A native window offers text input, so a focused field takes a composition's commit here as
    // it does there.
    let window = HeadlessWindow::new(width, height)
        .with_text_input()
        .with_insets(insets)
        .with_platform(platform);
    let mut host = HeadlessHost::new(window).with_dev_agent(&mut agent);
    attach(&host)?;
    for _ in 0..STARTUP_FRAMES {
        frame(&mut host, period);
    }
    let start = Instant::now();
    let mut elapsed = Duration::ZERO;
    let mut conversation = service
        .connect(start + elapsed)
        .map_err(|refused| refused.to_string())?;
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
                    return Err("the app's window closed, and the app exited".to_owned());
                }
                conversation.poll(start + elapsed);
            }
        }
        if !flush(&mut conversation, outbox) {
            break;
        }
        if conversation.is_closed() {
            return Err("the headless app's agent closed the conversation".to_owned());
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

/// Run one frame `dt` after the last. A failure the frame contained, which the headless host
/// raises out of its pump, is dropped, as a runner logs it and goes on: the panic hook has
/// printed it, and the next frame runs.
fn frame(host: &mut HeadlessHost, dt: Duration) {
    drop(catch(|| {
        let _ = host.pump(dt);
    }));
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

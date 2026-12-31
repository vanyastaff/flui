//! An app to look into, and the inspector's connection to it as a test holds it.

use std::error::Error;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flui::geometry::Offset;
use flui::prelude::*;
use flui::widgets::DragSlot;
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::method::{AppTrail, Method as _};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::session::AppDescription;
use flui_driver::trace::TraceOptions;
use flui_driver::{Driver, Endpoint};
use flui_inspector::{Inspector, Subject};
use flui_interaction::events::{make_down_event, make_up_event};
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::PointerKind;
use flui_platform::{
    DisplayKey, DisplayRegistry, EventTime, PlatformInput, RefreshPeriod, WindowDisplay,
};
use flui_runtime::snapshot::{WindowSnapshotAnswer, WindowSnapshotFormat, WindowSnapshotPixels};
use flui_testing::agent_service::{HeadlessAgentService, HeadlessConversation};
use flui_testing::eventually;
use flui_testing::host::{
    HeadlessDevAgent, HeadlessHost, HeadlessWindow, HeadlessWindowId, HostClock,
};
use tokio::sync::watch;

/// What the app has to show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Showing {
    count: u32,
    /// What only a screen reader is told.
    spoken: &'static str,
    /// How long the page takes to build.
    toil: Duration,
}

/// A counter whose number is changed from outside it, as a click or a message of its own would.
#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
pub struct Counter {
    showing: watch::Receiver<Showing>,
    clock: HostClock,
}

pub struct CounterState {
    showing: Signal<Showing>,
    _listening: Option<flui::scheduler::TaskToken>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> CounterState {
        let showing = ctx.signal(*self.showing.borrow());
        let writer = ctx.writer_source();
        let mut told = self.showing.clone();
        let listening = ctx.async_driver().map(|tasks| {
            tasks.spawn_local(Box::pin(async move {
                while told.changed().await.is_ok() {
                    let now = *told.borrow_and_update();
                    if writer
                        .write(|ctx| showing.set_if_changed(ctx, now))
                        .is_err()
                    {
                        return;
                    }
                }
            }))
        });
        CounterState {
            showing,
            _listening: listening,
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, view: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        MaterialApp::new(Tally {
            showing: self.showing.get(ctx),
            shown: self.showing,
            clock: view.clock.clone(),
        })
    }
}

/// The page: the number, and a button over a caption.
#[derive(Clone, StatelessView)]
struct Tally {
    showing: Showing,
    shown: Signal<Showing>,
    clock: HostClock,
}

impl StatelessView for Tally {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let Showing {
            count,
            spoken,
            toil,
        } = self.showing;
        // The frame clock is the test's, and the time line is timed by the machine's.
        self.clock.advance(toil);
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the build takes as long as the test says, by the clock the time line reads"
        )]
        std::thread::sleep(toil);
        let mut rows = vec![
            Text::new(format!("Count {count}")).boxed(),
            Semantics::new()
                .label(spoken)
                .child(SizedBox::square(1.0))
                .boxed(),
            // The square over the text: a click on them hits the square, and then the text.
            Stack::new((
                Text::new("Behind"),
                ColoredBox::new(Color::RED).child(SizedBox::square(16.0)),
            ))
            .boxed(),
        ];
        if (1..DONE).contains(&count) {
            rows.push(Caption { shown: self.shown }.boxed());
        }
        Scaffold::new().body(Column::new(rows))
    }
}

/// The count that the page has nothing more to count at.
pub const DONE: u32 = 1000;

/// What the page shows once it has counted: a click on it counts on, and it could be dragged.
#[derive(Clone, StatelessView)]
struct Caption {
    shown: Signal<Showing>,
}

/// A point of the caption, however high what is over it, and of the second window's page.
const IN_CAPTION: Offset = Offset::new(100.0, 180.0);

impl StatelessView for Caption {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let shown = self.shown;
        GestureDetector::new()
            .on_tap(move |ctx| shown.update(ctx, |showing| showing.count += 1))
            .on_long_press(move |ctx| shown.update(ctx, |showing| showing.count += 100))
            .drag(DragSlot::horizontal().on_update(|_, _| {}))
            .child(
                ColoredBox::new(Color::WHITE)
                    .child(SizedBox::new(300.0, 300.0).child(Text::new("Counting"))),
            )
    }
}

/// The second window's page, which says whether it was clicked.
#[derive(Clone, StatefulView)]
struct Aside;

struct AsideState {
    is_clicked: Signal<bool>,
}

impl StatefulView for Aside {
    type State = AsideState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> AsideState {
        AsideState {
            is_clicked: ctx.signal(false),
        }
    }
}

impl ViewState<Aside> for AsideState {
    fn build(&self, _view: &Aside, ctx: &dyn BuildContext) -> impl IntoView {
        let is_clicked = self.is_clicked;
        let says = if is_clicked.get(ctx) {
            "Clicked"
        } else {
            "Aside"
        };
        MaterialApp::new(
            Scaffold::new().body(
                GestureDetector::new()
                    .on_tap(move |ctx| is_clicked.set(ctx, true))
                    .child(SizedBox::new(300.0, 200.0).child(Text::new(says))),
            ),
        )
    }
}

/// What a client of the app's agent says to be let in.
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// How much later each frame of the app is.
const FRAME: Duration = Duration::from_millis(16);

/// The app a test's inspector looks into: on a thread of its own, its agent served on a port, as
/// a running app serves its own.
pub struct LookedInto {
    picture: WindowSnapshotAnswer,
    showing: watch::Sender<Showing>,
    /// Whether the app is too busy to answer the next question about its code.
    is_busy: Arc<AtomicBool>,
    door: Arc<Door>,
    run: Option<Run>,
}

/// The way to the app, which the inspector goes on a thread of its own.
#[derive(Default)]
struct Door {
    /// Where the app listens; `None` while it does not run.
    endpoint: watch::Sender<Option<Endpoint>>,
    connections: AtomicU32,
}

/// What a test does to the app's host, on the app's thread.
type Deed = Box<dyn FnOnce(&mut HeadlessHost, &mut HeadlessDevAgent) + Send>;

/// One run of the app, which ends once `deeds` is dropped.
struct Run {
    deeds: mpsc::Sender<Deed>,
    /// Told after each turn of the app: how many lines its clients have sent.
    turns: watch::Receiver<usize>,
    thread: JoinHandle<()>,
}

impl LookedInto {
    /// The app, running, and an inspector that connects to it.
    pub fn inspected() -> (Self, Inspector) {
        let (width, height) = (80, 60);
        let white = vec![u8::MAX; width as usize * height as usize * 4];
        let format = WindowSnapshotFormat::Rgba8Srgb;
        Self::pictured(WindowSnapshotPixels::new(format, width, height, white, 0))
    }

    /// As [`Self::inspected`], and `picture` is what the app answers of its window's.
    pub fn pictured(picture: impl Into<WindowSnapshotAnswer>) -> (Self, Inspector) {
        let door = Arc::new(Door::default());
        let mut app = Self {
            picture: picture.into(),
            showing: watch::Sender::default(),
            is_busy: Arc::default(),
            door: Arc::clone(&door),
            run: None,
        };
        app.start();
        let inspector = Inspector::new(move || {
            let endpoint = door.endpoint.borrow().clone();
            let endpoint = endpoint.ok_or("nobody is there")?;
            let subject = Subject::connect(&endpoint, TOKEN)?;
            door.connections.fetch_add(1, Ordering::Relaxed);
            Ok::<_, Box<dyn Error + Send + Sync>>(subject)
        });
        (app, inspector)
    }

    /// What `session` did to the app, as the trace in `dir` tells it.
    pub fn driven(&self, dir: &Path, options: TraceOptions, session: impl FnOnce(&mut Driver)) {
        let endpoint = self.door.endpoint.borrow().clone();
        let endpoint = endpoint.expect("the app runs");
        let wait = Duration::from_secs(10);
        let mut driver = Driver::attach(&endpoint, TOKEN, wait).expect("the driver's seat");
        driver.start_trace(options).expect("the trace starts");
        session(&mut driver);
        let kept = driver.finish_trace(&mut Report::new());
        let kept = kept.expect("the trace finishes").dir;
        assert_eq!(kept.as_deref(), Some(dir));
    }

    /// Has the app be too busy for the next question about its code.
    pub fn be_busy(&self) {
        self.is_busy.store(true, Ordering::Relaxed);
    }

    /// Whether no question about its code has come since [`Self::be_busy`].
    pub fn is_busy(&self) -> bool {
        self.is_busy.load(Ordering::Relaxed)
    }

    /// Has the app show `count`.
    pub fn count_to(&mut self, count: u32) {
        self.showing.send_modify(|showing| showing.count = count);
        self.with_host(|_, _| {});
    }

    /// Has the app show `count`, which takes it `toil` to build, and nothing else any time.
    pub fn toil_to(&mut self, count: u32, toil: Duration) {
        self.showing.send_modify(|showing| {
            showing.count = count;
            showing.toil = toil;
        });
        self.with_host(|_, _| {});
        self.showing
            .send_modify(|showing| showing.toil = Duration::ZERO);
        self.with_host(|_, _| {});
    }

    /// Puts the app's window on a display that shows a frame for `period`.
    pub fn put_on_display(&mut self, period: Duration) {
        self.with_host(move |host, _| {
            let id = DisplayRegistry::new().mint(&DisplayKey::Injected(1));
            let period = RefreshPeriod::try_from(period).expect("a period");
            let display = WindowDisplay::new(id.expect("an id"), Some(period));
            host.set_window_display(host.primary_window(), Some(display));
        });
    }

    /// Clicks the caption of the app, which counts on.
    pub fn click_caption(&mut self) {
        let window = self.with_host(|host, _| host.primary_window());
        self.click(window);
    }

    /// Presses and releases a key that the app has no use for, `at` a moment of its clock.
    pub fn press_a_key(&mut self, at: Duration) {
        let nanos = u64::try_from(at.as_nanos()).expect("a moment of this century");
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let time = EventTime::from_nanos(nanos);
            let key = Key::Named(NamedKey::F13);
            let event = PlatformInput::Keyboard(KeyEvent::new(state, key, Code::F13, time));
            self.with_host(move |host, _| host.dispatch(event));
        }
    }

    /// Presses the caption of the app until it counts a hundred on.
    pub fn press_caption_long(&mut self) {
        let mouse = PointerKind::Mouse;
        let input = |event: Result<_, _>| PlatformInput::Pointer(event.expect("a finite point"));
        let down = input(make_down_event(IN_CAPTION, mouse));
        let up = input(make_up_event(IN_CAPTION, mouse));
        self.with_host(move |host, _| {
            host.dispatch(down);
            host.clock().advance(Duration::from_secs(1));
        });
        self.with_host(move |host, _| host.dispatch(up));
    }

    /// Clicks `window` where its page listens for a click.
    pub fn click(&mut self, window: HeadlessWindowId) {
        let mouse = PointerKind::Mouse;
        for event in [
            make_down_event(IN_CAPTION, mouse),
            make_up_event(IN_CAPTION, mouse),
        ] {
            let event = PlatformInput::Pointer(event.expect("a finite point"));
            self.with_host(move |host, _| host.dispatch_to(window, event));
        }
    }

    /// Has the app tell a screen reader `spoken`, and show nothing new.
    pub fn say(&mut self, spoken: &'static str) {
        self.showing.send_modify(|showing| showing.spoken = spoken);
        self.with_host(|_, _| {});
    }

    /// Does `deed` to the app's host, and waits until the app has told its clients what came of it.
    pub fn with_host<R: Send + 'static>(
        &mut self,
        deed: impl FnOnce(&mut HeadlessHost, &mut HeadlessDevAgent) -> R + Send + 'static,
    ) -> R {
        let run = self.run.as_mut().expect("the app runs");
        let (done, answer) = mpsc::channel();
        let deed: Deed = Box::new(move |host, agent| {
            let _ = done.send(deed(host, agent));
        });
        run.deeds.send(deed).expect("the app runs");
        let answer = answer.recv().expect("the app runs");
        // The turn that did it, then two frames that show it.
        for _ in 0..3 {
            run.turns.mark_unchanged();
            eventually("the app turns", Duration::from_secs(30), || {
                let turned = run.turns.has_changed().expect("the app runs");
                turned.then_some(())
            });
        }
        answer
    }

    /// Opens a second window over the first.
    pub fn open_aside(&mut self) -> HeadlessWindowId {
        let aside = self.open_aside_unserved();
        self.with_host(move |host, agent| host.serve_window(aside, agent));
        aside
    }

    /// Opens a second window over the first, which the app's agent does not serve yet.
    pub fn open_aside_unserved(&mut self) -> HeadlessWindowId {
        self.with_host(|host, _| {
            let window = host.open_window(HeadlessWindow::new(300, 200));
            host.attach_to(window, &Aside).expect("the window is open");
            window
        })
    }

    /// How many lines the app's clients have sent it.
    pub fn heard(&self) -> usize {
        *self.run.as_ref().expect("the app runs").turns.borrow()
    }

    /// Ends the app; an inspector that connects is refused.
    pub fn quit(&mut self) {
        self.door.endpoint.send_replace(None);
        if let Some(run) = self.run.take() {
            drop(run.deeds);
            run.thread.join().expect("the app ends well");
        }
    }

    /// Starts the app anew.
    pub fn start(&mut self) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let endpoint = Endpoint::Forwarded(listener.local_addr().expect("the port's address"));
        let (deeds, asked) = mpsc::channel();
        let (turned, turns) = watch::channel(0);
        let picture = self.picture.clone();
        let showing = self.showing.subscribe();
        let is_busy = Arc::clone(&self.is_busy);
        let thread = std::thread::spawn(move || {
            run(&listener, picture, showing, &is_busy, &asked, &turned);
        });
        self.run = Some(Run {
            deeds,
            turns,
            thread,
        });
        self.door.endpoint.send_replace(Some(endpoint));
    }

    /// How often the inspector connected.
    pub fn connections(&self) -> u32 {
        self.door.connections.load(Ordering::Relaxed)
    }
}

/// What an app that is busy answers `lines`, if they are one question about its code.
fn refusal_of_code(lines: &[u8]) -> Option<String> {
    let request: serde_json::Value = serde_json::from_slice(lines).ok()?;
    if request["method"] != AppTrail::NAME {
        return None;
    }
    let error = ErrorObject::new(ErrorCode::Busy, "it has no time now");
    let answer = serde_json::json!({ "id": request["id"], "error": error });
    Some(format!("{answer}\n"))
}

/// Runs the app until a test drops its end of `deeds`.
fn run(
    listener: &TcpListener,
    picture: WindowSnapshotAnswer,
    showing: watch::Receiver<Showing>,
    is_busy: &AtomicBool,
    deeds: &mpsc::Receiver<Deed>,
    turned: &watch::Sender<usize>,
) {
    let about = AppDescription::new("counter", "headless");
    let service = HeadlessAgentService::with_screenshots(TOKEN, about, Duration::from_secs(30));
    let mut agent = service.dev_agent();
    let window = HeadlessWindow::new(800, 600).with_snapshot(picture);
    let mut host = HeadlessHost::new(window).with_dev_agent(&mut agent);
    let clock = host.clock().clone();
    host.attach(&Counter { showing, clock })
        .expect("a window with no root");
    listener.set_nonblocking(true).expect("a socket");
    let mut client: Option<(TcpStream, HeadlessConversation)> = None;
    let mut heard = 0;
    loop {
        match deeds.try_recv() {
            Ok(deed) => deed(&mut host, &mut agent),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return,
        }
        let _outcome = host.pump(FRAME);
        if let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(false).expect("a socket");
            // Paces the frames too.
            let pace = Some(Duration::from_millis(1));
            stream.set_read_timeout(pace).expect("a socket");
            let conversation = service.connect(Instant::now()).expect("a client at a time");
            client = Some((stream, conversation));
        }
        if let Some((stream, conversation)) = &mut client {
            let mut lines = [0; 4096];
            match stream.read(&mut lines) {
                Ok(0) => client = None,
                Ok(read) => {
                    let lines = &lines[..read];
                    heard += lines.split(|&byte| byte == b'\n').count() - 1;
                    match refusal_of_code(lines) {
                        Some(refusal) if is_busy.swap(false, Ordering::Relaxed) => {
                            let _ = stream.write_all(refusal.as_bytes());
                        }
                        _ => conversation.receive(lines, Instant::now()),
                    }
                }
                Err(_) => {}
            }
        } else {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: paces the frames as the socket's read timeout does once a client is there"
            )]
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some((stream, conversation)) = &mut client {
            conversation.poll(Instant::now());
            while let Some(frame) = conversation.transmit() {
                for bytes in frame.into_runs() {
                    // A client that has left is met by the next read.
                    let _ = stream.write_all(&bytes);
                }
            }
        }
        turned.send_replace(heard);
    }
}

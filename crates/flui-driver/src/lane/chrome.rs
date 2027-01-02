//! The Chrome lane: a web build of the app in headless Chrome, driven through the DevTools protocol over two
//! pipes that the driver alone holds (ADR-0238 §5, ADR-0531).
//!
//! - **Input.** The DevTools input domain, which Chrome delivers as trusted input through its own input
//!   pipeline (the page sees the events a person's devices make, with user activation): the mouse, touch
//!   and pen pointers, the wheel, keys, and an input method's composition ([`ime`]), which this lane alone
//!   sends. Text is typed a grapheme cluster at a time ([`keys`]).
//! - **Held input.** The protocol takes each event with the state around it, and the lane holds that state
//!   ([`devices`]): an event is recorded once the browser answered its command, and one it did not answer in
//!   time as possibly held. Nothing but the lane drives that browser, so a release, which runs on every exit,
//!   lets go of what is recorded, and fails with [`Error::ReleaseFailed`] naming what stays held. What was
//!   held in a document that ended is held no more, but a contact, which is cancelled before the next input.
//! - **Where.** The lane's screen is the page's viewport in device pixels; the window is the
//!   canvas `#flui-canvas` the web host draws the first window into, located again before every
//!   sequence, and refused when its size or the page's device pixel ratio is not the window's.
//! - **Capture.** `Page.captureScreenshot` clipped to the canvas, its base64 bounded and
//!   its PNG decoded by the driver's one decoder ([`screenshot`]), a [`crate::pixels::Image`].
//! - **Isolation.** The browser is always headless ([`crate::browser`]), so the lane is
//!   isolated and needs no user-activity guard.
//! - **Reading.** None: the canvas exposes no DOM accessibility tree for FLUI's nodes to a client
//!   of the browser, so `os_accessibility_tree` and `os_invoke` stay not supported.
//! - **Replay fidelity.** Positions are exact: one step a move, never interpolated.
//! - **Process.** The lane's session (`devtools`) owns the browser and the page's server
//!   (`page`), which end once its last handle went.
//!
//! A launch of a web build (`Artifact::WasmBundle`) serves the build, starts the Chrome of the host at the
//! launch's viewport, installs the page's launch object (the agent's endpoint and token) with a script that
//! runs before the app's module, and connects to the page's export (`connection::page`): no URL carries
//! the token.

pub mod devices;
pub(crate) mod devtools;
pub mod ime;
pub mod keys;
pub(crate) mod page;
pub mod screenshot;

pub use self::devtools::{MAX_MESSAGE, MAX_PENDING, PAGE_BYTES, PAGE_ROOM};

use std::path::Path;
use std::time::{Duration, Instant};

use flui_protocol::act::{Effect, EffectKind};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_protocol::launch::{ENDPOINT_EXTRA, TOKEN_EXTRA};
use flui_protocol::session::{Isolation, Placement};
use serde_json::{Value, json};

use self::devices::{Command, Devices, Release};
use self::devtools::{COMMAND_TIMEOUT, Failure, PageLines, PendingCommand, Session, returned};
use self::page::PageServer;
use crate::browser::{self, StartingBrowser};
use crate::coordinates::WindowGeometry;

use crate::error::{Error, Result};
use crate::lane::{ActivityGuard, Lane, LaneCapabilities, PositionFidelity, release_outcome};
use crate::page_launch::{self, PageOrigin};
use crate::steps::OsEvent;

/// The lane's name.
pub const NAME: &str = "chrome";

/// The id the web host gives the canvas of the page's first window.
pub const CANVAS_ID: &str = "flui-canvas";

/// How far the canvas's CSS size may be from the window's logical size: the page lays the canvas
/// out in fractions of a pixel.
const SIZE_TOLERANCE: f64 = 1.0;

/// How far the page's device pixel ratio may be from the window's scale.
const SCALE_TOLERANCE: f64 = 1e-3;

/// How long a browser may take to start and open its tab: a cold start in a fresh profile on a busy machine
/// takes tens of seconds.
const START_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the page may take to load.
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// How many commands of one event are on their way at once: a text's keys are not awaited one by one, and
/// leave room for the page's connection within [`MAX_PENDING`].
const BATCH: usize = 32;
const _: () = assert!(BATCH < MAX_PENDING);

/// Reads the canvas's rect in the viewport, the device pixel ratio and how far the document is scrolled;
/// `null` without the canvas.
const LOCATE: &str = "(id) => {
    const canvas = document.getElementById(id);
    if (canvas === null) { return null; }
    const rect = canvas.getBoundingClientRect();
    return [rect.left, rect.top, rect.width, rect.height, devicePixelRatio, scrollX, scrollY];
}";

/// Where the canvas is: its top-left in the viewport and its size, in CSS pixels, the device pixel ratio, and
/// how far the document is scrolled.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Canvas {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    ratio: f64,
    scroll_x: f64,
    scroll_y: f64,
}

/// The Chrome lane on one tab: see the [module docs](self).
pub struct ChromeLane {
    session: Session,
    canvas: Option<Canvas>,
    devices: Devices,
    /// How many documents of the app had ended when `devices` was last used: one more, and what they held
    /// went with it.
    documents_ended: u64,
}

impl std::fmt::Debug for ChromeLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChromeLane")
            .field("canvas", &self.canvas)
            .field("devices", &self.devices)
            .finish_non_exhaustive()
    }
}

impl ChromeLane {
    pub(crate) fn new(session: Session) -> Self {
        Self {
            documents_ended: session.documents_ended(),
            session,
            canvas: None,
            devices: Devices::new(),
        }
    }

    fn locate(&mut self) -> Result<Canvas> {
        let located = returned(
            self.session.evaluate(
                LOCATE,
                &[Value::from(CANVAS_ID).to_string()],
                COMMAND_TIMEOUT,
            ),
            "Runtime.evaluate",
        )?;
        let located = located.get("value").unwrap_or(&Value::Null);
        if located.is_null() {
            return Err(Error::not_supported(
                "window_position",
                format!("the page shows no canvas #{CANVAS_ID} to place the window on"),
            ));
        }
        let numbers: Vec<f64> = located
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        let canvas = match *numbers {
            [left, top, width, height, ratio, scroll_x, scroll_y] if ratio > 0.0 => Canvas {
                left,
                top,
                width,
                height,
                ratio,
                scroll_x,
                scroll_y,
            },
            _ => {
                return Err(lane_error(format!(
                    "the page placed its canvas as {located}"
                )));
            }
        };
        self.canvas = Some(canvas);
        Ok(canvas)
    }

    /// The canvas located last; the lane locates it before every sequence.
    fn canvas(&self) -> Result<Canvas> {
        self.canvas
            .ok_or_else(|| lane_error("the window was not located before its input".to_owned()))
    }

    /// Forgets what a document that ended held.
    fn follow_document(&mut self) {
        let ended = self.session.documents_ended();
        if ended != self.documents_ended {
            self.documents_ended = ended;
            self.devices.end_document();
        }
    }

    /// Plays the commands of one event, in order and into one document, and answers the first failure with
    /// its method: nothing is sent past a command that was not handed over.
    fn play(&self, commands: Vec<Command>) -> std::result::Result<(), (Failure, &'static str)> {
        let mut commands = commands.into_iter().peekable();
        while commands.peek().is_some() {
            let mut pending_commands = Vec::with_capacity(BATCH);
            for (method, params) in commands.by_ref().take(BATCH) {
                let command =
                    self.session
                        .post_input(method, params, COMMAND_TIMEOUT, self.documents_ended);
                let is_posted = command.is_ok();
                pending_commands.push((method, command));
                if !is_posted {
                    break;
                }
            }
            for (method, posted) in pending_commands {
                posted
                    .and_then(PendingCommand::answer)
                    .map_err(|failure| (failure, method))?;
            }
        }
        Ok(())
    }

    /// Sends every release at once, each awaited against one deadline, and records what Chrome took.
    fn let_go(&mut self, releases: &[Release]) -> Result<()> {
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let mut held = Vec::new();
        let mut why = None;
        for batch in releases.chunks(BATCH) {
            let left = deadline.saturating_duration_since(Instant::now());
            let pending_commands: Vec<_> = batch
                .iter()
                .map(|release| {
                    let (method, params) = release.command.clone();
                    self.session
                        .post_input(method, params, left, self.documents_ended)
                })
                .collect();
            for (release, posted) in batch.iter().zip(pending_commands) {
                match posted.and_then(PendingCommand::answer) {
                    Ok(_) => self.devices.let_go(release),
                    Err(Failure::Refused(_)) if release.is_refused_when_idle() => {
                        self.devices.let_go(release);
                    }
                    // A contact is Chrome's own: the next document needs it cancelled.
                    Err(Failure::NoDocument(_)) if release.is_refused_when_idle() => {}
                    // What the document held went with it.
                    Err(Failure::NoDocument(_) | Failure::Gone(_)) => {
                        self.devices.let_go(release);
                    }
                    Err(failure) => {
                        held.extend(release.what.iter().cloned());
                        if release.is_left_once_refused() {
                            self.devices.let_go(release);
                        }
                        why.get_or_insert_with(|| failure.into_error(release.command.0));
                    }
                }
            }
        }
        match why {
            None => Ok(()),
            Some(why) => Err(Error::ReleaseFailed {
                lane: NAME.to_owned(),
                held,
                message: why.to_string(),
                first: None,
            }),
        }
    }
}

fn lane_error(message: String) -> Error {
    Error::Lane {
        lane: NAME.to_owned(),
        unavailable: false,
        message,
    }
}

/// An acting command's failure: one the browser did not answer may have run.
fn acting(failure: Failure, method: &str) -> Error {
    match failure {
        Failure::Timeout => Error::Timeout {
            awaited: crate::error::AwaitedCondition::Host,
            effect: Some(Effect::new(EffectKind::MayHaveRun).detail(format!(
                "the browser did not answer `{method}` in time; it may have taken the input"
            ))),
            message: format!("the browser did not answer `{method}` in time"),
            retry: flui_protocol::error::Retry::Never,
        },
        other => other.into_error(method),
    }
}

impl Lane for ChromeLane {
    fn name(&self) -> &str {
        NAME
    }

    fn capabilities(&self) -> LaneCapabilities {
        LaneCapabilities::new(
            vec![
                PointerDevice::Mouse,
                PointerDevice::Touch,
                PointerDevice::Pen,
            ],
            true,
            Isolation::HeadlessBrowser,
            PositionFidelity::Exact,
        )
        .compositions()
    }

    fn guard(&mut self) -> Option<&mut dyn ActivityGuard> {
        None
    }

    fn locate_window(&mut self, placement: &Placement) -> Result<WindowGeometry> {
        let canvas = self.locate()?;
        if (canvas.ratio - placement.scale).abs() > SCALE_TOLERANCE {
            return Err(Error::invalid_argument(format!(
                "the page's device pixel ratio is {}, and window {} is at scale {}",
                canvas.ratio, placement.window, placement.scale
            )));
        }
        let same_size = (canvas.width - placement.size.width).abs() <= SIZE_TOLERANCE
            && (canvas.height - placement.size.height).abs() <= SIZE_TOLERANCE;
        if !same_size {
            return Err(Error::invalid_argument(format!(
                "the canvas #{CANVAS_ID} is {} x {} CSS pixels, and window {} is {} x {}",
                canvas.width,
                canvas.height,
                placement.window,
                placement.size.width,
                placement.size.height
            )));
        }
        Ok(WindowGeometry::new(
            LogicalPoint::new(canvas.left, canvas.top),
            placement.size,
            placement.scale,
        ))
    }

    fn check(&mut self, events: &[OsEvent]) -> Result<()> {
        self.follow_document();
        self.devices.begin_sequence();
        let ratio = self.canvas.map_or(1.0, |canvas| canvas.ratio);
        // Each event as it would be sent after the ones before it.
        let mut devices = self.devices.clone();
        for event in events {
            devices.commands(event, ratio)?;
            devices.record(event, ratio);
        }
        Ok(())
    }

    fn waited(&mut self, pause: Duration) {
        self.devices.record(&OsEvent::Pause(pause), 1.0);
    }

    fn send(&mut self, event: &OsEvent) -> Result<()> {
        if self.devices.is_touched() {
            self.let_go(&self.devices.releases())?;
            if self.devices.is_touched() {
                return Err(lane_error(
                    "the page shows no document of the app to take input".to_owned(),
                ));
            }
        }
        let ratio = self.canvas()?.ratio;
        let commands = self.devices.commands(event, ratio)?;
        let is_one = commands.len() == 1;
        let sent = self.play(commands);
        match &sent {
            Ok(()) => self.devices.record(event, ratio),
            // The document it was held in took it along.
            Err((Failure::NoDocument(_), _)) if matches!(event, OsEvent::KeyUp(_)) => return Ok(()),
            // Refused whole, or never handed over, it changed nothing.
            Err((Failure::Refused(_) | Failure::Busy, _)) if is_one => {}
            Err(_) => self.devices.record_unanswered(event, ratio),
        }
        sent.map_err(|(failure, method)| acting(failure, method))
    }

    fn capture_window(&mut self, placement: &Placement) -> Result<crate::pixels::Image> {
        self.locate_window(placement)?;
        let canvas = self.canvas()?;
        let shot = self.session.asked(
            "Page.captureScreenshot",
            json!({
                "format": "png",
                "optimizeForSpeed": true,
                "captureBeyondViewport": false,
                "clip": {
                    // In the document, not the viewport.
                    "x": canvas.left + canvas.scroll_x,
                    "y": canvas.top + canvas.scroll_y,
                    "width": canvas.width,
                    "height": canvas.height,
                    "scale": 1,
                },
            }),
            COMMAND_TIMEOUT,
        )?;
        let data = shot
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| lane_error("the browser's screenshot carries no data".to_owned()))?;
        screenshot::decode(data)
    }

    fn release_all(&mut self) -> Result<()> {
        self.follow_document();
        let released = self.let_go(&self.devices.releases());
        let left_open = self.devices.leave_open().map_or(Ok(()), |composition| {
            Err(Error::ReleaseFailed {
                lane: NAME.to_owned(),
                held: vec![composition],
                message:
                    "the browser did not say whether it took the last step of the composition; \
                              the next change of focus commits it"
                        .to_owned(),
                first: None,
            })
        });
        release_outcome([released, left_open])
    }
}

/// A web build at `bundle` launched in headless Chrome: served on the loopback and opened at `viewport`, its
/// launch object holding `token` installed before its module runs. The session owns the server and the
/// browser.
///
/// # Errors
///
/// [`Error::Lane`], marked as a host that cannot run the lane only when it has no Chrome: one that does not
/// start is a failure, and so is each step.
pub(crate) fn launch(
    bundle: &Path,
    viewport: (u32, u32),
    token: &str,
) -> Result<(Session, PageLines)> {
    let page = PageServer::serve(bundle)?;
    let unavailable = |message: String| Error::Lane {
        lane: NAME.to_owned(),
        unavailable: true,
        message,
    };
    let chrome = browser::installed().ok_or_else(|| {
        unavailable("no Chrome on this host; set FLUI_CHROME to its executable".to_owned())
    })?;
    let StartingBrowser {
        browser,
        commands,
        messages,
        mut stderr,
    } = browser::start(&chrome, viewport)?;
    let url = page.url();
    let (session, lines) = Session::attach(
        commands,
        messages,
        Some(Box::new((browser, page))),
        Instant::now() + START_TIMEOUT,
    )
    .map_err(|error| {
        lane_error(format!(
            "{} did not start: {error}\n{}",
            chrome.display(),
            stderr.tail()
        ))
    })?;
    open(&session, &url, viewport, token)?;
    Ok((session, lines))
}

/// Opens the app at `url` in the tab of `session`, `token` in its launch object.
///
/// # Errors
///
/// The browser's; [`Error::InvalidArgument`] for a URL that is no page's.
pub(crate) fn open(
    session: &Session,
    url: &str,
    (width, height): (u32, u32),
    token: &str,
) -> Result<()> {
    let origin = PageOrigin::of(url)
        .ok_or_else(|| Error::invalid_argument(format!("{url} is no page's address")))?;
    let preload = page_launch::preload(
        &origin,
        &[
            (ENDPOINT_EXTRA, crate::connection::page::PAGE_EXPORT),
            (TOKEN_EXTRA, token),
        ],
    );
    session.asked(
        "Emulation.setDeviceMetricsOverride",
        json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
        COMMAND_TIMEOUT,
    )?;
    session.open(url, origin, &preload, LOAD_TIMEOUT)
}

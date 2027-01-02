//! The layouts the server keeps of the app's windows, which `window_layout_shifts` compares
//! (ADR-0589 §5). They outlive the connections and the runs of the app, since what a model edits is
//! seen in the run after.

use std::collections::VecDeque;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use flui_protocol::layout::{LayoutPin, LayoutShiftsParams, LayoutShiftsReading};
use flui_protocol::session::{ClientRole, RunMark};
use flui_protocol::snapshot::SNAPSHOT_NODES;
use flui_protocol::tree::{ReadQuery, WindowId};
use flui_protocol::wait::WaitEnd;
use serde_json::Value;

use super::App;
use crate::{Driver, Error, Interrupt, Result};

/// The most layouts kept beside those from before the last reload, of all windows; the oldest goes first.
const KEPT: usize = 16;

/// The most windows read before a reload.
const WINDOWS: usize = 8;

/// How long a window may take to settle before it is read as it is.
const SETTLING: Duration = Duration::from_secs(5);

/// The same before a reload, which is not to wait for a screen that never rests.
const SETTLING_FOR_A_RELOAD: Duration = Duration::from_millis(400);

/// How long a reload waits for the layouts from before it in all. An app that hangs is one a model
/// reloads.
const HOLDS_A_RELOAD: Duration = Duration::from_secs(1);

/// How often it looks meanwhile whether anybody still waits for it.
const LOOK: Duration = Duration::from_millis(20);

/// The layouts.
#[derive(Debug, Default)]
pub(super) struct Layouts {
    /// Those of answers, and those from before the reloads but the last; the oldest first.
    kept: VecDeque<CachedLayout>,
    /// Those from before the last reload, one for each window that could be read.
    before_the_reload: Option<Vec<CachedLayout>>,
    /// How many there were at that reload.
    at_the_reload: u64,
    /// How many were ever kept: the number of the last.
    count: u64,
}

#[derive(Debug)]
struct CachedLayout {
    number: u64,
    layout: LayoutRead,
}

impl CachedLayout {
    /// The name an answer gives it.
    fn name(&self) -> String {
        format!("l{}", self.number)
    }
}

/// One window at one frame.
#[derive(Debug, PartialEq, Eq)]
struct LayoutRead {
    /// The run of the app it was read from.
    run: RunMark,
    /// Its number in that run. A run numbers its windows as they open, so the window an app starts with
    /// has one number in every run.
    window: WindowId,
    pin: LayoutPin,
    settled: bool,
}

impl Layouts {
    /// Keeps the layout of each window `app` shows, which a build is about to replace. One that cannot be
    /// read in time is left out, and the next answer says so: the reload is what was asked for. Once
    /// `interrupt` is raised there is no reload, and what was kept before stays as it is. The connection is
    /// one of its own, so no call of the model's is said to have lost one.
    pub(super) fn keep_before_a_reload(&mut self, app: Option<App>, interrupt: &Interrupt) {
        let layouts = app.map_or_else(Vec::new, |app| read_in_time(app, interrupt));
        if interrupt.is_raised() {
            return;
        }
        for kept in self.before_the_reload.take().unwrap_or_default() {
            self.push(kept);
        }
        let before = layouts.into_iter().map(|layout| self.numbered(layout));
        self.before_the_reload = Some(before.collect());
        self.at_the_reload = self.count;
    }

    /// Forgets them all: another app is started, whose windows are other windows. No name is given again.
    pub(super) fn forget(&mut self) {
        *self = Self {
            count: self.count,
            ..Self::default()
        };
    }

    /// Answers `window.layout_shifts` with `params`, as the wire writes both.
    pub(super) fn answer(&mut self, connection: &mut Driver, params: Value) -> Result<Value> {
        let params = serde_json::from_value(params).map_err(|why| {
            Error::invalid_argument(format!(
                "the parameters of `window.layout_shifts` were not read: {why}"
            ))
        })?;
        let reading = self.shifts(connection, &params)?;
        serde_json::to_value(reading).map_err(|why| Error::Protocol {
            message: format!("the answer of `window.layout_shifts` was not written: {why}"),
        })
    }

    fn shifts(
        &mut self,
        connection: &mut Driver,
        params: &LayoutShiftsParams,
    ) -> Result<LayoutShiftsReading> {
        // Refused before the window is waited for.
        self.compared_with(params)?;
        let now = read_layout(connection, params.window, SETTLING)?;
        let mut reading = LayoutShiftsReading::new(String::new());
        reading.settled = now.settled;
        match self.compared_with(params)? {
            Some(from) => {
                reading.from = Some(from.name());
                reading.since_reload = self.is_before(from);
                reading.restarted = from.layout.run != now.run;
                reading.settled &= from.layout.settled;
                reading.shifts = from.layout.pin.shifts_to(&now.pin);
            }
            None => reading.since_reload = self.before_the_reload.is_some(),
        }
        reading.layout = self.keep(now);
        if reading.from.is_none() {
            // Named once now is kept, which may have pushed the oldest out.
            let mut names = self.of(params.window).map(CachedLayout::name);
            reading.earlier = names.find(|name| *name != reading.layout);
        }
        Ok(reading)
    }

    /// The layouts of `window`, the last first.
    fn of(&self, window: WindowId) -> impl Iterator<Item = &CachedLayout> {
        let before = self.before_the_reload.iter().flatten();
        let mut all: Vec<&CachedLayout> = (self.kept.iter().chain(before))
            .filter(|kept| kept.layout.window == window)
            .collect();
        all.sort_unstable_by_key(|kept| std::cmp::Reverse(kept.number));
        all.into_iter()
    }

    /// The layout `params` names, or else the one from before the last reload; where that was not read, or
    /// there was none, the last answer's since.
    fn compared_with(&self, params: &LayoutShiftsParams) -> Result<Option<&CachedLayout>> {
        let window = params.window;
        let Some(name) = &params.from else {
            let before =
                (self.before_the_reload.iter().flatten()).find(|kept| kept.layout.window == window);
            let since = || {
                self.of(window)
                    .next()
                    .filter(|kept| kept.number > self.at_the_reload)
            };
            return Ok(before.or_else(since));
        };
        let named = self.of(window).find(|kept| kept.name() == *name);
        named.map(Some).ok_or_else(|| {
            let names: Vec<String> = self.of(window).map(CachedLayout::name).collect();
            Error::invalid_argument(if names.is_empty() {
                format!("no layout of {window} is kept yet: leave `from` out")
            } else {
                format!(
                    "no layout of {window} is kept under that name, but these are, the last first: {}",
                    names.join(", ")
                )
            })
        })
    }

    /// Keeps the layout of an answer, and answers its name: that of the last one where nothing changed
    /// since, so a question asked again and again pushes none out. It is not that of one a question with no
    /// `from` would pass over.
    fn keep(&mut self, layout: LayoutRead) -> String {
        let last = self.of(layout.window).next();
        let last = last.filter(|last| last.number > self.at_the_reload || self.is_before(last));
        if let Some(last) = last.filter(|last| last.layout == layout) {
            return last.name();
        }
        let kept = self.numbered(layout);
        let name = kept.name();
        self.push(kept);
        name
    }

    /// Whether `kept` is one from before the last reload.
    fn is_before(&self, kept: &CachedLayout) -> bool {
        let mut before = self.before_the_reload.iter().flatten();
        before.any(|before| before.number == kept.number)
    }

    fn numbered(&mut self, layout: LayoutRead) -> CachedLayout {
        self.count += 1;
        CachedLayout {
            number: self.count,
            layout,
        }
    }

    fn push(&mut self, kept: CachedLayout) {
        let place = self
            .kept
            .partition_point(|other| other.number < kept.number);
        self.kept.insert(place, kept);
        if self.kept.len() > KEPT {
            self.kept.pop_front();
        }
    }
}

/// The layouts of the windows of `app` that can be read while a reload waits, and until `interrupt` is
/// raised.
fn read_in_time(app: App, interrupt: &Interrupt) -> Vec<LayoutRead> {
    let deadline = Instant::now() + HOLDS_A_RELOAD;
    let (reader, layouts) = mpsc::channel();
    let given_up = Interrupt::new();
    let until = given_up.clone();
    // Without a thread nothing is read, which the next answer says.
    let _ = thread::Builder::new()
        .name("flui-mcp-layouts".to_owned())
        .spawn(move || read_every_window(&app, &until, &reader));
    let mut layout_reads = Vec::new();
    while !interrupt.is_raised() {
        let left = deadline.saturating_duration_since(Instant::now());
        match layouts.recv_timeout(left.min(LOOK)) {
            Ok(layout) => layout_reads.push(layout),
            Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
            Err(_) => break,
        }
    }
    // The thread ends by itself, however long the app takes to answer.
    given_up.raise();
    layout_reads
}

/// Reads each window of `app` for `layouts`, over a connection that ends with it, until `interrupt` is
/// raised. One that cannot be read is left out.
fn read_every_window(app: &App, interrupt: &Interrupt, layouts: &Sender<LayoutRead>) {
    let role = ClientRole::Observer;
    let Ok(mut connection) =
        Driver::connect(&app.endpoint, &app.token, role, HOLDS_A_RELOAD, interrupt)
    else {
        return;
    };
    connection.interruptible(interrupt, |connection| {
        let windows = connection.windows().unwrap_or_default();
        for window in windows.into_iter().take(WINDOWS) {
            let layout_read = read_layout(connection, window, SETTLING_FOR_A_RELOAD);
            let is_over = match layout_read {
                Ok(layout) => layouts.send(layout).is_err(),
                Err(_) => !connection.is_connected(),
            };
            if is_over || interrupt.is_raised() {
                return;
            }
        }
    });
}

/// The layout of `window`, which may take `limit` to settle.
fn read_layout(connection: &mut Driver, window: WindowId, limit: Duration) -> Result<LayoutRead> {
    let run = connection.hello().epoch.mark();
    let mut shown = connection.window(window);
    let settled = shown.settle(limit)?.end == WaitEnd::Satisfied;
    let tree = shown.read_with(ReadQuery::new().max_nodes(SNAPSHOT_NODES))?;
    let pin = LayoutPin::of(&tree).ok_or_else(|| {
        Error::invalid_argument(format!(
            "the window shows more than {SNAPSHOT_NODES} elements, or none with a place in it: its \
             layout is not compared"
        ))
    })?;
    Ok(LayoutRead {
        run,
        window,
        pin,
        settled,
    })
}

//! The task that keeps the desk in step with the app.

use std::convert::Infallible;
use std::error::Error;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui::scheduler::TimerHandle;
use flui::view::background::Background;
use flui::view::{SignalError, SignalWriteExt, WriterSource};
use tokio::sync::watch;

use crate::desk::{AppReply, Desk, Status};
use crate::facts::Facts;
use crate::look::{ChosenItem, SceneNow};
use crate::subject::{Code, ReadError, Reading, Sight, Subject, WindowCoverage};
use crate::timeline::{ChosenFrame, Strip, Timeline};
use crate::tree::{Cure, Refusal};
use crate::work::Sheet;

/// How many times longer the app is left alone than its last reading took, up to [`LONGEST_REST`].
/// A reading runs on the app's own thread, so an app that is animating spends a fifth of its time
/// on being read.
const REST: u32 = 4;

/// The longest the app is left alone after a reading. One may wait seconds for the frame of a
/// covered window, which costs the app nothing.
const LONGEST_REST: Duration = Duration::from_secs(1);

/// How long after a reading or a connection that failed the app is asked again.
const RETRY: Duration = Duration::from_secs(1);

/// How long the strip of the frames stands before it shows the ones that came since: an app that
/// is animating tells one for each turn of its display.
const STRIP_REST: Duration = Duration::from_millis(100);

/// How long the app is left alone between two readings of the time line it records, at the least:
/// longer after a reading that took long, as [`REST`] says.
const WORK_REST: Duration = Duration::from_millis(250);

/// Why there is no app to read.
pub(crate) type WhyNot = Box<dyn Error + Send + Sync>;

/// Connects to an app.
pub(crate) type Connect = Arc<dyn Fn() -> Result<Subject, WhyNot> + Send + Sync>;

/// The task that reads the app.
pub(crate) struct Reader {
    desk: Desk,
    background: Background,
    timer: TimerHandle,
    writer: WriterSource,
}

impl Reader {
    pub(crate) const fn new(
        desk: Desk,
        background: Background,
        timer: TimerHandle,
        writer: WriterSource,
    ) -> Self {
        Self {
            desk,
            background,
            timer,
            writer,
        }
    }

    /// Holds one conversation after another: an app that ended is often started again, and the
    /// last of it stays on the desk until then.
    pub(crate) async fn run(self, connect: Connect) {
        loop {
            let why = match self.converse(Arc::clone(&connect)).await {
                Ok(never) => match never {},
                Err(why) => why,
            };
            self.set_status(Status::Away(why.to_string().into()));
            self.timer.sleep(RETRY).await;
        }
    }

    /// Connects, and reads the app until it is gone.
    async fn converse(&self, connect: Connect) -> Result<Infallible, WhyNot> {
        let subject = self
            .background
            .compute(move || connect())
            .into_future()
            .await??;
        let name = Arc::clone(subject.name());
        // A signal refuses a write only once its element has gone, and this task goes with it.
        self.writer.write(|ctx| self.desk.app.set(ctx, name))?;
        let timeline = subject.timeline();
        tokio::select! {
            never = self.read_app(subject) => never,
            never = self.show_frames(timeline) => never,
        }
    }

    /// Reads the app until it is gone.
    async fn read_app(&self, mut subject: Subject) -> Result<Infallible, WhyNot> {
        let mut news = subject.news();
        // What the app was asked for last, answered or not.
        let mut asked: Option<Sight> = None;
        // The frame that is on the desk; `None` while a reading is owed, since there was none yet
        // or the last one failed.
        let mut seen: Option<WindowCoverage> = None;
        // The node or the frame that what the app said on the desk is of.
        let mut described: Option<ChosenItem> = None;
        // When the app is asked again what led to that frame, which it was too busy to say.
        let mut is_due = None;
        // When the app may be read again.
        let mut rested = self.timer.now();
        // Whether the app was asked to record the time line, and when what it wrote since is read.
        let mut recording = false;
        let mut work_is_due = self.timer.now();
        loop {
            let choice = self.choice()?;
            let told = *news.borrow_and_update();
            let is_owed = seen.is_none_or(|seen| seen.is_owed_more(told, choice.live));
            // What a person asks for is read at once.
            let reads_window =
                asked != Some(choice.sight) || (is_owed && self.timer.now() >= rested);
            let is_described = described == choice.chosen_item
                && is_due.is_none_or(|is_due| self.timer.now() < is_due);
            let work_is_owed =
                choice.records != recording || (choice.records && self.timer.now() >= work_is_due);
            if !reads_window && is_described && !work_is_owed {
                tokio::select! {
                    biased;
                    () = self.desk.look.asked.notified() => {}
                    told = news.changed() => {
                        if told.is_err() {
                            return Err(match subject.ended() {
                                Some(why) => why.into(),
                                None => "it closed the connection".into(),
                            });
                        }
                    }
                    () = self.timer.sleep_until(rested), if is_owed => {}
                    () = self.timer.sleep_until(is_due.unwrap_or(rested)), if is_due.is_some() => {}
                    () = self.timer.sleep_until(work_is_due), if choice.records => {}
                }
                continue;
            }

            let began = self.timer.now();
            let Choice {
                sight,
                chosen_item,
                records,
                ..
            } = choice;
            // What a node says changes with the app. What led to a frame does not, and the app
            // holds it for so long only.
            // A turn that only reads the time line asks nothing else.
            let asks_of_it = !is_described
                || (reads_window && !matches!(chosen_item, Some(ChosenItem::Frame(_))));
            let records = work_is_owed.then_some(records);
            let has_its_frame =
                asked == Some(sight) && seen.is_some_and(|seen| seen.has_its_frame(told));
            if reads_window {
                asked = Some(sight);
            }
            let (back, chosen_item, answer) = self
                .background
                .compute(move || {
                    let answer = read(
                        &mut subject,
                        reads_window.then_some(sight),
                        chosen_item.as_ref(),
                        asks_of_it,
                        records,
                    );
                    (subject, chosen_item, answer)
                })
                .into_future()
                .await?;
            subject = back;
            let now = self.timer.now();
            match answer {
                Ok((reading, reported_item, recorded)) => {
                    if let Some(wanted) = records {
                        recording = wanted;
                        // An app that refused is asked again as one that could not be read is.
                        // A reading runs on the app's own thread, as that of its window does.
                        let rest = match &recorded {
                            Some(Err(_)) => RETRY,
                            Some(Ok(_)) | None => {
                                ((now - began) * REST).clamp(WORK_REST, LONGEST_REST)
                            }
                        };
                        work_is_due = now + rest;
                        self.show_work(recorded)?;
                    }
                    if let Some(Reading { seen: read, .. }) = reading {
                        let read = if has_its_frame {
                            read.after_its_frame()
                        } else {
                            read
                        };
                        seen = Some(read);
                        rested = now
                            + if read.wants_a_moment() {
                                RETRY
                            } else {
                                ((now - began) * REST).min(LONGEST_REST)
                            };
                    }
                    match &reported_item {
                        ReportedItem::Nothing => {}
                        ReportedItem::OfFrame(_, Err(refusal))
                            if refusal.cure == Some(Cure::AMoment) =>
                        {
                            is_due = Some(now + RETRY);
                        }
                        ReportedItem::OfFrame(..) | ReportedItem::OfNode(_) => is_due = None,
                    }
                    described = chosen_item;
                    self.show(reading, reported_item)?;
                }
                Err(error @ ReadError::Ended(_)) => return Err(error.into()),
                Err(error) => {
                    seen = None;
                    rested = now + RETRY;
                    self.set_status(Status::Troubled(error.to_string().into()));
                }
            }
        }
    }

    /// What a person has chosen by now.
    fn choice(&self) -> Result<Choice, SignalError> {
        self.writer.write(|ctx| {
            Ok(Choice {
                sight: Sight {
                    window: self.desk.window.peek(ctx, |window| *window)?,
                    tree: self.desk.look.tree.peek(ctx, |tree| *tree)?,
                },
                chosen_item: self.desk.look.chosen_item.peek(ctx, Clone::clone)?,
                live: self.desk.live.peek(ctx, |live| *live)?,
                records: self.desk.records.peek(ctx, |records| *records)?,
            })
        })
    }

    /// Keeps the strip in step with the frames the app tells for as long as it does.
    async fn show_frames(&self, mut told: watch::Receiver<Timeline>) -> Result<Infallible, WhyNot> {
        loop {
            let strip = told.borrow_and_update().strip();
            if let Some(strip) = strip
                && self.show_strip(strip)?
            {
                self.timer.sleep(STRIP_REST).await;
            }
            tokio::select! {
                changed = told.changed() => {
                    if changed.is_err() {
                        // The reading says why the conversation is over.
                        return std::future::pending().await;
                    }
                }
                () = self.desk.released.notified() => {}
            }
        }
    }

    /// Puts `strip` on the desk unless the one there is to stand still, and answers whether it did.
    fn show_strip(&self, strip: Strip) -> Result<bool, SignalError> {
        let desk = &self.desk;
        self.writer.write(|ctx| {
            let stage = strip.stage;
            let is_still =
                !desk.live.peek(ctx, |live| *live)? || desk.is_held.peek(ctx, |held| *held)?;
            // One with no frame yet has nothing that could move away.
            let has_frames_of_it = |strip: &Option<Strip>| {
                let strip = strip.as_ref();
                strip.is_some_and(|strip| strip.stage == stage && !strip.frames.is_empty())
            };
            if is_still && desk.strip.peek(ctx, has_frames_of_it)? {
                return Ok(false);
            }
            desk.strip.set(ctx, Some(strip))?;
            // A frame of another window or run is none of this strip.
            let is_gone = desk
                .look
                .chosen_item
                .peek(ctx, |chosen_item| match chosen_item {
                    Some(ChosenItem::Frame(chosen)) => chosen.stage != stage,
                    Some(ChosenItem::Node(_)) | None => false,
                })?;
            if is_gone {
                desk.look.chosen_item.set(ctx, None)?;
                desk.look.asked.notify_one();
            }
            Ok(true)
        })
    }

    /// Puts what was read on the desk. What was told of a node or a frame says nothing of whether
    /// the window can be read, so what stands in the way of that stays.
    fn show(
        &self,
        reading: Option<Reading>,
        reported_item: ReportedItem,
    ) -> Result<(), SignalError> {
        self.writer.write(|ctx| {
            if let Some(reading) = reading {
                if let Some(scene) = reading.scene {
                    let scene = SceneNow::Here(Rc::new(scene));
                    self.desk.look.scene.set(ctx, scene)?;
                }
                self.desk.status.set_if_changed(ctx, Status::Reading)?;
            }
            let reply = match reported_item {
                ReportedItem::OfNode(facts) => AppReply::OfNode(facts.into()),
                ReportedItem::OfFrame(frame, code) => {
                    let code = code.map(Rc::new).map_err(|refusal| refusal.why);
                    AppReply::OfFrame(frame, code)
                }
                ReportedItem::Nothing => return Ok(()),
            };
            self.desk.reply.set(ctx, reply)
        })
    }

    /// Puts the time line on the desk, or why the app records none. The last one stays when it
    /// records no more.
    fn show_work(&self, recorded: Option<Result<Sheet, Refusal>>) -> Result<(), SignalError> {
        self.writer.write(|ctx| {
            let why_not = match recorded {
                Some(Ok(sheet)) => {
                    self.desk.sheet.set_if_changed(ctx, Some(sheet))?;
                    None
                }
                Some(Err(refusal)) => Some(refusal.why),
                None => None,
            };
            self.desk.no_sheet.set_if_changed(ctx, why_not)?;
            Ok(())
        })
    }

    fn set_status(&self, status: Status) {
        // Refused only once the inspector's element has gone, and this task goes with it.
        let _ = self
            .writer
            .write(|ctx| self.desk.status.set_if_changed(ctx, status));
    }
}

/// What a person chose, which says what is read.
#[derive(Debug)]
struct Choice {
    sight: Sight,
    chosen_item: Option<ChosenItem>,
    live: bool,
    /// Whether the app is to record the time line of the window.
    records: bool,
}

/// What the app told of the one that was chosen.
#[derive(Debug)]
enum ReportedItem {
    /// What a node says about itself; empty where nothing is chosen.
    OfNode(Vec<Facts>),
    /// The code that led to a frame, or why the app does not say.
    OfFrame(ChosenFrame, Result<Code, Refusal>),
    /// It was not asked again.
    Nothing,
}

/// What one turn of the reading brought: the window, what the app told of the chosen one, and the
/// time line it records.
type Turn = (
    Option<Reading>,
    ReportedItem,
    Option<Result<Sheet, Refusal>>,
);

/// The window `sight` names, if it is to be read, then what the app tells of `chosen_item`, if it
/// `asks_of_it`, and then the time line it `records`, if that is asked or called off.
fn read(
    subject: &mut Subject,
    sight: Option<Sight>,
    chosen_item: Option<&ChosenItem>,
    asks_of_it: bool,
    records: Option<bool>,
) -> Result<Turn, ReadError> {
    let reading = sight.map(|sight| subject.read(sight)).transpose()?;
    let reported_item = match chosen_item {
        _ if !asks_of_it => ReportedItem::Nothing,
        None => ReportedItem::OfNode(Vec::new()),
        Some(ChosenItem::Node(node)) => ReportedItem::OfNode(subject.read_facts(node)?),
        Some(ChosenItem::Frame(frame)) => {
            ReportedItem::OfFrame(frame.clone(), subject.read_code(frame)?)
        }
    };
    let recorded = match records {
        Some(wanted) => subject.record(wanted)?,
        None => None,
    };
    Ok((reading, reported_item, recorded))
}

//! The task that keeps the desk in step with the app.

use std::convert::Infallible;
use std::error::Error;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui::scheduler::TimerHandle;
use flui::view::background::Background;
use flui::view::{SignalError, SignalWriteExt, WriterSource};

use crate::desk::{Desk, Status};
use crate::facts::Facts;
use crate::subject::{ReadError, Reading, Seen, Sight, Subject};
use crate::tree::Pick;

/// How many times longer the app is left alone than its last reading took, up to [`LONGEST_REST`].
/// A reading runs on the app's own thread, so an app that is animating spends a fifth of its time
/// on being read.
const REST: u32 = 4;

/// The longest the app is left alone after a reading. One may wait seconds for the frame of a
/// covered window, which costs the app nothing.
const LONGEST_REST: Duration = Duration::from_secs(1);

/// How long after a reading or a connection that failed the app is asked again.
const RETRY: Duration = Duration::from_secs(1);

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
        let mut subject = self
            .background
            .compute(move || connect())
            .into_future()
            .await??;
        let mut news = subject.news();
        let name = Arc::clone(subject.name());
        // A signal refuses a write only once its element has gone, and this task goes with it.
        self.writer.write(|ctx| self.desk.app.set(ctx, name))?;

        // What the app was asked for last, answered or not.
        let mut asked: Option<Sight> = None;
        // The frame that is on the desk; `None` while a reading is owed, since there was none yet
        // or the last one failed.
        let mut seen: Option<Seen> = None;
        // The node whose properties are on the desk.
        let mut described: Option<Pick> = None;
        // When the app may be read again.
        let mut rested = self.timer.now();
        loop {
            let choice = self.choice()?;
            let told = *news.borrow_and_update();
            let is_owed = seen.is_none_or(|seen| seen.is_owed_more(told, choice.live));
            // What a person asks for is read at once.
            let reads_window =
                asked != Some(choice.sight) || (is_owed && self.timer.now() >= rested);
            if !reads_window && described == choice.selected {
                tokio::select! {
                    biased;
                    () = self.desk.asked.notified() => {}
                    told = news.changed() => {
                        if told.is_err() {
                            return Err(match subject.ended() {
                                Some(why) => why.into(),
                                None => "it closed the connection".into(),
                            });
                        }
                    }
                    () = self.timer.sleep_until(rested), if is_owed => {}
                }
                continue;
            }

            let began = self.timer.now();
            let Choice {
                sight, selected, ..
            } = choice;
            let has_its_frame =
                asked == Some(sight) && seen.is_some_and(|seen| seen.has_its_frame(told));
            if reads_window {
                asked = Some(sight);
            }
            let (back, selected, answer) = self
                .background
                .compute(move || {
                    let answer = read(
                        &mut subject,
                        reads_window.then_some(sight),
                        selected.as_ref(),
                    );
                    (subject, selected, answer)
                })
                .into_future()
                .await?;
            subject = back;
            let now = self.timer.now();
            match answer {
                Ok((reading, facts)) => {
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
                    described = selected;
                    self.show(reading, facts)?;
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
                    tree: self.desk.tree.peek(ctx, |tree| *tree)?,
                },
                selected: self.desk.selected.peek(ctx, Clone::clone)?,
                live: self.desk.live.peek(ctx, |live| *live)?,
            })
        })
    }

    /// Puts what was read on the desk. Properties alone say nothing of whether the window can be
    /// read, so what stands in the way of that stays.
    fn show(&self, reading: Option<Reading>, facts: Vec<Facts>) -> Result<(), SignalError> {
        self.writer.write(|ctx| {
            if let Some(reading) = reading {
                if let Some(scene) = reading.scene {
                    self.desk.scene.set(ctx, Some(Rc::new(scene)))?;
                }
                self.desk.status.set_if_changed(ctx, Status::Reading)?;
            }
            self.desk.facts.set(ctx, facts.into())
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
    selected: Option<Pick>,
    live: bool,
}

/// The window `sight` names, if it is to be read, and then what `selected` says about itself.
fn read(
    subject: &mut Subject,
    sight: Option<Sight>,
    selected: Option<&Pick>,
) -> Result<(Option<Reading>, Vec<Facts>), ReadError> {
    let reading = sight.map(|sight| subject.read(sight)).transpose()?;
    let facts = match selected {
        Some(node) => subject.read_facts(node)?,
        None => Vec::new(),
    };
    Ok((reading, facts))
}

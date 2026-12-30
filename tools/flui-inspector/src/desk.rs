//! What the panes show and what a person chose.

use std::rc::Rc;
use std::sync::Arc;

use flui::prelude::*;
use flui::scheduler::TaskToken;
use flui::view::SignalError;
use flui::view::background::BackgroundCapability;
use tokio::sync::Notify;

use crate::facts::Facts;
use crate::look::Look;
use crate::reader::{Connect, Reader};
use crate::saving::Saving;
use crate::subject::Code;
use crate::timeline::{ChosenFrame, Strip};
use crate::tree::{Stage, TreeKind};
use crate::work::Sheet;

/// How the conversation with the app stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    /// The app has not answered yet.
    Connecting,
    /// The last reading is on the desk.
    Reading,
    /// The app answered that it cannot be read now; the reading before it stays.
    Troubled(Arc<str>),
    /// There is no app to read, and why; one that comes back is read again.
    Away(Arc<str>),
}

/// The two sets of panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    /// The trees, the picture and the properties.
    Inspect,
    /// The time line of the window's work.
    Work,
}

/// What the app answered of the one that was chosen.
#[derive(Debug, Clone)]
pub(crate) enum Said {
    /// All that the chosen node and those of its counterparts whose trees are read say about
    /// themselves; empty where nothing is chosen.
    OfNode(Rc<[Facts]>),
    /// The code that led to the frame, or why the app does not say.
    OfFrame(ChosenFrame, Result<Rc<Code>, Arc<str>>),
}

/// The signals the panes read and write. Two desks are equal when they are the same one.
#[derive(Debug, Clone)]
pub(crate) struct Desk {
    /// The window that is read, and what of it is looked at.
    pub(crate) look: Look,
    pub(crate) status: Signal<Status>,
    /// The name of the app.
    pub(crate) app: Signal<Arc<str>>,
    pub(crate) said: Signal<Said>,
    /// The last frames of the window.
    pub(crate) strip: Signal<Option<Strip>>,
    /// How long the display of the strip's window shows a frame, in microseconds, by itself: it
    /// stays as the frames go by.
    pub(crate) period: Signal<Option<(Stage, u64)>>,
    /// Whether the panes follow the app's frames.
    pub(crate) live: Signal<bool>,
    /// Whether the strip of the frames stands still under the pointer, which could not meet a
    /// frame of an app that is animating otherwise.
    pub(crate) is_held: Signal<bool>,
    pub(crate) window: Signal<Option<Stage>>,
    /// Which of the two sets of panes is shown.
    pub(crate) tab: Signal<Tab>,
    /// Whether the app is asked to record the time line of the window.
    pub(crate) records: Signal<bool>,
    /// The time line as it was read last; it stays once the app records no more.
    pub(crate) sheet: Signal<Option<Sheet>>,
    /// Why the app records none, where it was asked and does not.
    pub(crate) no_sheet: Signal<Option<Arc<str>>>,
    /// Writes the time line to a file.
    pub(crate) saving: Rc<Saving>,
    /// Rung when the strip may move on.
    pub(crate) released: Rc<Notify>,
}

impl PartialEq for Desk {
    fn eq(&self, other: &Self) -> bool {
        self.look == other.look
    }
}

impl Desk {
    /// A desk, and the task that keeps it in step with the app `connect` reaches, for as long as
    /// the token is held.
    pub(crate) fn open(ctx: &dyn LifecycleContext, connect: Connect) -> (Self, Option<TaskToken>) {
        let hands = ctx
            .capability::<BackgroundCapability>()
            .ok()
            .zip(ctx.timer())
            .zip(ctx.async_driver());
        let status = match hands {
            Some(_) => Status::Connecting,
            None => Status::Away("this window has no background work to read the app with".into()),
        };
        let desk = Self::with(ctx, status, None);
        let reading = hands.map(|((background, timer), tasks)| {
            let reader = Reader::new(desk.clone(), background, timer, ctx.writer_source());
            tasks.spawn_local(Box::pin(reader.run(connect)))
        });
        (desk, reading)
    }

    /// A desk with `sheet` on it and no app.
    pub(crate) fn of(ctx: &dyn LifecycleContext, sheet: Sheet) -> Self {
        let status = Status::Away("a file is shown".into());
        Self::with(ctx, status, Some(sheet))
    }

    /// A desk with `sheet` on it, and nothing else.
    fn with(ctx: &dyn LifecycleContext, status: Status, sheet: Option<Sheet>) -> Self {
        Self {
            look: Look::at(
                ctx,
                TreeKind::Widgets,
                None,
                "The app is shown here once it answers.",
            ),
            status: ctx.signal(status),
            app: ctx.signal("app".into()),
            said: ctx.signal(Said::OfNode(Rc::new([]))),
            strip: ctx.signal(None),
            period: ctx.signal(None),
            live: ctx.signal(true),
            is_held: ctx.signal(false),
            window: ctx.signal(None),
            tab: ctx.signal(Tab::Inspect),
            records: ctx.signal(false),
            sheet: ctx.signal(sheet),
            no_sheet: ctx.signal(None),
            saving: Saving::new(ctx),
            released: Rc::new(Notify::new()),
        }
    }

    /// Looks into `window`.
    pub(crate) fn look_into(
        &self,
        ctx: &mut EventContext<'_>,
        window: Stage,
    ) -> Result<(), SignalError> {
        self.window.set(ctx, Some(window))?;
        self.look.pointed.set(ctx, None)?;
        self.look.choose(ctx, None)
    }

    /// Has the strip of the frames stand still, or lets it move on.
    pub(crate) fn hold_strip(
        &self,
        ctx: &mut EventContext<'_>,
        is_held: bool,
    ) -> Result<(), SignalError> {
        self.is_held.set_if_changed(ctx, is_held)?;
        self.released.notify_one();
        Ok(())
    }

    /// Has the app record the time line of the window, or record no more.
    pub(crate) fn record(
        &self,
        ctx: &mut EventContext<'_>,
        records: bool,
    ) -> Result<(), SignalError> {
        self.records.set(ctx, records)?;
        self.look.asked.notify_one();
        Ok(())
    }

    /// Follows the app's frames, or keeps the reading that is shown.
    pub(crate) fn follow_frames(
        &self,
        ctx: &mut EventContext<'_>,
        live: bool,
    ) -> Result<(), SignalError> {
        self.live.set(ctx, live)?;
        self.look.asked.notify_one();
        self.released.notify_one();
        Ok(())
    }
}

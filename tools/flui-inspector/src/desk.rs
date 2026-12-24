//! What the panes show and what a person chose.

use std::rc::Rc;
use std::sync::Arc;

use flui::prelude::*;
use flui::scheduler::TaskToken;
use flui::view::SignalError;
use flui::view::background::BackgroundCapability;
use tokio::sync::Notify;

use crate::facts::Facts;
use crate::reader::{Connect, Reader};
use crate::subject::Scene;
use crate::tree::{Listed, Pick, Stage, TreeKind};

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

/// The signals the panes read and write. Two desks are equal when they are the same one.
#[derive(Debug, Clone)]
pub(crate) struct Desk {
    pub(crate) status: Signal<Status>,
    /// The name of the app.
    pub(crate) app: Signal<Arc<str>>,
    pub(crate) scene: Signal<Option<Rc<Scene>>>,
    /// All that the selected node and those of its counterparts whose trees are read say about
    /// themselves.
    pub(crate) facts: Signal<Rc<[Facts]>>,
    /// The tree that is listed.
    pub(crate) tree: Signal<TreeKind>,
    /// Which widgets are listed; the other trees are listed whole.
    pub(crate) widgets: Signal<Listed>,
    /// Whether the panes follow the app's frames.
    pub(crate) live: Signal<bool>,
    pub(crate) window: Signal<Option<Stage>>,
    pub(crate) selected: Signal<Option<Pick>>,
    /// The node under the pointer.
    pub(crate) pointed: Signal<Option<Pick>>,
    /// Rung when a person asked for something that has to be read.
    pub(crate) asked: Rc<Notify>,
}

impl PartialEq for Desk {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.asked, &other.asked)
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
        let desk = Self {
            status: ctx.signal(status),
            app: ctx.signal("app".into()),
            scene: ctx.signal(None),
            facts: ctx.signal(Rc::new([])),
            tree: ctx.signal(TreeKind::Widgets),
            widgets: ctx.signal(Listed::Own),
            live: ctx.signal(true),
            window: ctx.signal(None),
            selected: ctx.signal(None),
            pointed: ctx.signal(None),
            asked: Rc::new(Notify::new()),
        };
        let reading = hands.map(|((background, timer), tasks)| {
            let reader = Reader::new(desk.clone(), background, timer, ctx.writer_source());
            tasks.spawn_local(Box::pin(reader.run(connect)))
        });
        (desk, reading)
    }

    /// Lists `tree`.
    pub(crate) fn look_at(
        &self,
        ctx: &mut EventContext<'_>,
        tree: TreeKind,
    ) -> Result<(), SignalError> {
        self.tree.set(ctx, tree)?;
        self.pointed.set(ctx, None)?;
        self.asked.notify_one();
        Ok(())
    }

    /// Looks into `window`.
    pub(crate) fn look_into(
        &self,
        ctx: &mut EventContext<'_>,
        window: Stage,
    ) -> Result<(), SignalError> {
        self.window.set(ctx, Some(window))?;
        self.pointed.set(ctx, None)?;
        self.select(ctx, None)
    }

    /// Selects `node`, or nothing.
    pub(crate) fn select(
        &self,
        ctx: &mut EventContext<'_>,
        node: Option<Pick>,
    ) -> Result<(), SignalError> {
        self.selected.set_if_changed(ctx, node)?;
        self.asked.notify_one();
        Ok(())
    }

    /// Marks `node` as the one under the pointer.
    pub(crate) fn point_at(
        &self,
        ctx: &mut EventContext<'_>,
        node: Option<Pick>,
    ) -> Result<(), SignalError> {
        self.pointed.set_if_changed(ctx, node)?;
        Ok(())
    }

    /// Unmarks `node`, which the pointer left, unless it is at another one already.
    pub(crate) fn leave(&self, ctx: &mut EventContext<'_>, node: &Pick) -> Result<(), SignalError> {
        if self.pointed.peek(ctx, |pointed| {
            pointed.as_ref().is_some_and(|at| at.is_same_node(node))
        })? {
            self.pointed.set(ctx, None)?;
        }
        Ok(())
    }

    /// Follows the app's frames, or keeps the reading that is shown.
    pub(crate) fn follow_frames(
        &self,
        ctx: &mut EventContext<'_>,
        live: bool,
    ) -> Result<(), SignalError> {
        self.live.set(ctx, live)?;
        self.asked.notify_one();
        Ok(())
    }
}

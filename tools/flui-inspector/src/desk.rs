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
use crate::subject::{Code, Scene};
use crate::timeline::{ChosenFrame, Strip};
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

/// What a person chose, to be told all of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Chosen {
    /// A node of one of the trees.
    Node(Pick),
    /// One of the app's last frames.
    Frame(ChosenFrame),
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
    pub(crate) status: Signal<Status>,
    /// The name of the app.
    pub(crate) app: Signal<Arc<str>>,
    pub(crate) scene: Signal<Option<Rc<Scene>>>,
    pub(crate) said: Signal<Said>,
    /// The last frames of the window.
    pub(crate) strip: Signal<Option<Strip>>,
    /// The tree that is listed.
    pub(crate) tree: Signal<TreeKind>,
    /// Which widgets are listed; the other trees are listed whole.
    pub(crate) widgets: Signal<Listed>,
    /// Whether the panes follow the app's frames.
    pub(crate) live: Signal<bool>,
    /// Whether the strip of the frames stands still under the pointer, which could not meet a
    /// frame of an app that is animating otherwise.
    pub(crate) is_held: Signal<bool>,
    pub(crate) window: Signal<Option<Stage>>,
    pub(crate) chosen: Signal<Option<Chosen>>,
    /// The node under the pointer.
    pub(crate) pointed: Signal<Option<Pick>>,
    /// Rung when a person asked for something that has to be read.
    pub(crate) asked: Rc<Notify>,
    /// Rung when the strip may move on.
    pub(crate) released: Rc<Notify>,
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
            said: ctx.signal(Said::OfNode(Rc::new([]))),
            strip: ctx.signal(None),
            tree: ctx.signal(TreeKind::Widgets),
            widgets: ctx.signal(Listed::Own),
            live: ctx.signal(true),
            is_held: ctx.signal(false),
            window: ctx.signal(None),
            chosen: ctx.signal(None),
            pointed: ctx.signal(None),
            asked: Rc::new(Notify::new()),
            released: Rc::new(Notify::new()),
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
        self.choose(ctx, None)
    }

    /// Chooses a node, a frame, or nothing.
    pub(crate) fn choose(
        &self,
        ctx: &mut EventContext<'_>,
        chosen: Option<Chosen>,
    ) -> Result<(), SignalError> {
        self.chosen.set_if_changed(ctx, chosen)?;
        self.asked.notify_one();
        Ok(())
    }

    /// The node that is chosen, for a view that shows where it is.
    pub(crate) fn chosen_node(&self, ctx: &dyn BuildContext) -> Option<Pick> {
        match self.chosen.get(ctx)? {
            Chosen::Node(node) => Some(node),
            Chosen::Frame(_) => None,
        }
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
        self.released.notify_one();
        Ok(())
    }
}

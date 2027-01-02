//! What a person looks at of a window: its scene, the tree that is listed, and the node they chose.

use std::rc::Rc;

use flui::prelude::*;
use flui::view::SignalError;
use tokio::sync::Notify;

use crate::subject::Scene;
use crate::timeline::ChosenFrame;
use crate::tree::{ListedNodes, Pick, TreeKind};

/// What a person chose, to be told all of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChosenItem {
    /// A node of one of the trees.
    Node(Pick),
    /// One of the app's last frames.
    Frame(ChosenFrame),
}

/// Which way what stands in a row is gone through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    Back,
    On,
}

/// What there is to see of the window now. Two are equal when they are the same scene or nothing for
/// the same reason.
#[derive(Debug, Clone)]
pub(crate) enum SceneNow {
    /// The window as it is where a person looks.
    Here(Rc<Scene>),
    /// The window as it was where a person looked before. It stays until the other one is read, and
    /// nothing is marked on it or picked from it: a node there is not where it is now.
    Left(Rc<Scene>),
    /// None, and what is said in its place.
    Absent(&'static str),
}

impl PartialEq for SceneNow {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Here(this), Self::Here(other)) | (Self::Left(this), Self::Left(other)) => {
                Rc::ptr_eq(this, other)
            }
            (Self::Absent(this), Self::Absent(other)) => this == other,
            _ => false,
        }
    }
}

impl SceneNow {
    /// The scene to draw, or what is said in its place.
    pub(crate) fn scene(&self) -> Result<&Rc<Scene>, &'static str> {
        match self {
            Self::Here(scene) | Self::Left(scene) => Ok(scene),
            Self::Absent(why) => Err(why),
        }
    }

    pub(crate) const fn is_here(&self) -> bool {
        matches!(self, Self::Here(_))
    }

    /// The same as a person goes elsewhere.
    pub(crate) fn left(&self) -> Self {
        match self {
            Self::Here(scene) | Self::Left(scene) => Self::Left(Rc::clone(scene)),
            Self::Absent(why) => Self::Absent(why),
        }
    }

    /// The same as a person comes back before another one was read.
    pub(crate) fn back(&self) -> Self {
        match self {
            Self::Here(scene) | Self::Left(scene) => Self::Here(Rc::clone(scene)),
            Self::Absent(why) => Self::Absent(why),
        }
    }
}

/// The signals the panes of the tree and the picture read and write, whether the scene is of an app
/// that runs or of a trace. Two are equal when they are the same one.
#[derive(Debug, Clone)]
pub(crate) struct Look {
    pub(crate) scene: Signal<SceneNow>,
    /// The tree that is listed.
    pub(crate) tree: Signal<TreeKind>,
    /// Which widgets are listed; the other trees are listed whole.
    pub(crate) widgets: Signal<ListedNodes>,
    pub(crate) chosen_item: Signal<Option<ChosenItem>>,
    /// How often a person chose: what they did after one choice is not taken for what they did
    /// after another, even where both chose the same.
    pub(crate) choices: Signal<u64>,
    /// The node under the pointer.
    pub(crate) pointed: Signal<Option<Pick>>,
    /// Rung when a person asked for something that has to be read.
    pub(crate) asked: Rc<Notify>,
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.asked, &other.asked)
    }
}

impl Look {
    /// A look at `tree` with `chosen_item` in it, which says `absent` until there is a scene.
    pub(crate) fn at(
        ctx: &dyn LifecycleContext,
        tree: TreeKind,
        chosen_item: Option<ChosenItem>,
        absent: &'static str,
    ) -> Self {
        Self {
            scene: ctx.signal(SceneNow::Absent(absent)),
            tree: ctx.signal(tree),
            widgets: ctx.signal(ListedNodes::Own),
            chosen_item: ctx.signal(chosen_item),
            choices: ctx.signal(0),
            pointed: ctx.signal(None),
            asked: Rc::new(Notify::new()),
        }
    }

    /// Lists `tree`.
    pub(crate) fn list(
        &self,
        ctx: &mut EventContext<'_>,
        tree: TreeKind,
    ) -> Result<(), SignalError> {
        self.tree.set(ctx, tree)?;
        self.pointed.set(ctx, None)?;
        self.asked.notify_one();
        Ok(())
    }

    /// Chooses a node, a frame, or nothing.
    pub(crate) fn choose(
        &self,
        ctx: &mut EventContext<'_>,
        chosen_item: Option<ChosenItem>,
    ) -> Result<(), SignalError> {
        self.chosen_item.set_if_changed(ctx, chosen_item)?;
        let choices = self.choices.peek(ctx, |choices| *choices)?;
        self.choices.set(ctx, choices + 1)?;
        self.asked.notify_one();
        Ok(())
    }

    /// Whether the scene a person sees is of where they look.
    pub(crate) fn is_here(&self, ctx: &EventContext<'_>) -> Result<bool, SignalError> {
        self.scene.peek(ctx, SceneNow::is_here)
    }

    /// Chooses what a person picked of the scene they see, a node or nothing.
    pub(crate) fn pick(
        &self,
        ctx: &mut EventContext<'_>,
        node: Option<Pick>,
    ) -> Result<(), SignalError> {
        if self.is_here(ctx)? {
            self.choose(ctx, node.map(ChosenItem::Node))?;
        }
        Ok(())
    }

    /// The node that is chosen, for a view that shows where it is.
    pub(crate) fn chosen_node(&self, ctx: &dyn BuildContext) -> Option<Pick> {
        match self.chosen_item.get(ctx)? {
            ChosenItem::Node(node) => Some(node),
            ChosenItem::Frame(_) => None,
        }
    }

    /// Marks `node` as the one under the pointer.
    pub(crate) fn point_at(
        &self,
        ctx: &mut EventContext<'_>,
        node: Option<Pick>,
    ) -> Result<(), SignalError> {
        let is_here = self.is_here(ctx)?;
        self.pointed.set_if_changed(ctx, node.filter(|_| is_here))?;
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
}

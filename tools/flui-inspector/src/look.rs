//! What a person looks at of a window: its scene, the tree that is listed, and the node they chose.

use std::rc::Rc;

use flui::prelude::*;
use flui::view::SignalError;
use tokio::sync::Notify;

use crate::subject::Scene;
use crate::timeline::ChosenFrame;
use crate::tree::{Listed, Pick, TreeKind};

/// What a person chose, to be told all of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Chosen {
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

/// The signals the panes of the tree and the picture read and write, whether the scene is of an app
/// that runs or of a trace. Two are equal when they are the same one.
#[derive(Debug, Clone)]
pub(crate) struct Look {
    pub(crate) scene: Signal<Option<Rc<Scene>>>,
    /// The tree that is listed.
    pub(crate) tree: Signal<TreeKind>,
    /// Which widgets are listed; the other trees are listed whole.
    pub(crate) widgets: Signal<Listed>,
    pub(crate) chosen: Signal<Option<Chosen>>,
    /// The node under the pointer.
    pub(crate) pointed: Signal<Option<Pick>>,
    /// Rung when a person asked for something that has to be read.
    pub(crate) asked: Rc<Notify>,
    /// What is said in place of a scene that is not there.
    pub(crate) absent: &'static str,
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.asked, &other.asked)
    }
}

impl Look {
    /// A look at `tree` with `chosen` in it, which says `absent` while there is no scene.
    pub(crate) fn at(
        ctx: &dyn LifecycleContext,
        tree: TreeKind,
        chosen: Option<Chosen>,
        absent: &'static str,
    ) -> Self {
        Self {
            scene: ctx.signal(None),
            tree: ctx.signal(tree),
            widgets: ctx.signal(Listed::Own),
            chosen: ctx.signal(chosen),
            pointed: ctx.signal(None),
            asked: Rc::new(Notify::new()),
            absent,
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
}

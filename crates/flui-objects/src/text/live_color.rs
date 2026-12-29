//! The colour a text render object reads at paint for the text that names no
//! fill (ADR-0423 §4).

use flui_foundation::panic::FirstPanic;
use flui_painting::PaintValue;
use flui_painting::styling::Color;
use flui_rendering::{
    RenderUpdateImpact,
    pipeline::{LocalRenderInvalidationHandle, LocalRenderNode},
};

use crate::paint_subscriptions::PaintSubscriptions;

/// The live colour of a text, if it has one, and what marks the text for
/// paint when the colour changes. A text without one asks the heap for
/// nothing.
#[derive(Debug, Default)]
pub(super) struct LiveColor {
    /// The object's node while it is attached.
    node: Option<LocalRenderNode>,
    live: Option<Box<Followed>>,
}

#[derive(Debug)]
struct Followed {
    color: PaintValue<Color>,
    subscription: PaintSubscriptions<1>,
}

impl LiveColor {
    /// The colour now; `None` where the text has no live one.
    pub(super) fn get(&self) -> Option<Color> {
        self.live.as_ref().map(|live| live.color.get())
    }

    /// The object's node while it is attached.
    pub(super) fn node(&self) -> Option<&LocalRenderNode> {
        self.node.as_ref()
    }

    /// Follows `color` in place of the one before it.
    pub(super) fn set(&mut self, color: Option<PaintValue<Color>>) -> RenderUpdateImpact {
        if self.live.as_ref().map(|live| &live.color) == color.as_ref() {
            return RenderUpdateImpact::NONE;
        }
        let next = color.map(|color| {
            Box::new(Followed {
                color,
                subscription: PaintSubscriptions::default(),
            })
        });
        let replaced = std::mem::replace(&mut self.live, next);
        let mut failure = FirstPanic::new();
        self.follow(&mut failure);
        // The replaced source may be its owner's last, whose drop runs
        // application code.
        failure.retire(replaced);
        failure.resume();
        RenderUpdateImpact::PAINT
    }

    /// Marks the object through `handle` from now on.
    pub(super) fn attach(&mut self, handle: &LocalRenderInvalidationHandle) {
        self.node = Some(handle.node());
        let mut failure = FirstPanic::new();
        self.follow(&mut failure);
        failure.resume();
    }

    /// Marks nothing any more.
    pub(super) fn detach(&mut self) {
        let mut failure = FirstPanic::new();
        if let Some(live) = &mut self.live {
            live.subscription.detach(&mut failure);
        }
        self.node = None;
        failure.resume();
    }

    fn follow(&mut self, failure: &mut FirstPanic) {
        if let (Some(node), Some(live)) = (&self.node, &mut self.live)
            && let Some(handle) = node.handle()
        {
            let source = [live.color.listenable()];
            live.subscription.attach(handle, &source, failure);
        }
    }
}

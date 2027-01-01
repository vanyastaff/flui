//! The colour a text render object reads at paint for the text that names no
//! fill (ADR-0423 §4).

use std::rc::Rc;

use flui_foundation::Subscription;
use flui_foundation::panic::FirstPanic;
use flui_painting::PaintValue;
use flui_painting::styling::Color;
use flui_rendering::{
    RenderUpdateImpact,
    pipeline::{LocalRenderInvalidationHandle, LocalRenderNode},
};

/// The live colour of a text, if it has one, and what marks the text for
/// paint when the colour changes. A text without one asks the heap for
/// nothing.
#[derive(Debug, Default)]
pub(super) struct LiveColor {
    /// The object's node while it is attached.
    node: Option<LocalRenderNode>,
    live: Option<Box<ColorSubscription>>,
}

#[derive(Debug)]
struct ColorSubscription {
    color: PaintValue<Color>,
    /// Held while the object is attached and the colour is read from a source. What it calls is
    /// not gated (`crate::subscription`).
    subscription: Option<Subscription>,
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
            Box::new(ColorSubscription {
                color,
                subscription: None,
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
        self.node = None;
        if let Some(subscription) = self.live.as_mut().and_then(|live| live.subscription.take()) {
            subscription.detach();
        }
    }

    fn follow(&mut self, failure: &mut FirstPanic) {
        if let (Some(node), Some(live)) = (&self.node, &mut self.live)
            && let Some(handle) = node.handle()
            && let Some(source) = live.color.listenable()
        {
            if let Some(before) = live.subscription.take() {
                failure.contain(|| before.detach());
            }
            live.subscription = failure.contain(|| {
                source.listen(Rc::new(move || {
                    // Refused once the attachment is withdrawn: nothing to mark.
                    let _ = handle.request_update(RenderUpdateImpact::PAINT);
                }))
            });
        }
    }
}

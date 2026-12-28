//! A mounted text's place in the [`SelectionArea`](super::SelectionArea)
//! around it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::panic::FirstPanic;
use flui_objects::SubtreeAnchor;
use flui_painting::styling::Color;
use flui_painting::typography::PlaceholderOrdinal;
use flui_semantics::SemanticsAnchor;
use flui_view::{BoxedView, LifecycleContext, ViewExt};

use super::order::InlineHost;
use super::{
    Highlight, ScopeData, SelectableEntry, SelectionRegistry, SelectionScope, TextsChange,
};

/// A text's entry in the registry of the area it belongs to. The text's
/// state holds it while an area is above the text, and gives it up with
/// [`leave`](Self::leave).
pub(in crate::text) struct SelectionMembership {
    entry: Rc<SelectableEntry>,
    registry: Rc<SelectionRegistry>,
    /// The colour the area highlights with.
    color: Color,
}

impl SelectionMembership {
    /// Brings `held` to the area around `ctx`, and depends on it: joins the
    /// area, moves over from another with the same entry, takes its place in
    /// the text around it, or leaves where there is none. A text that joins
    /// publishes its paragraph's id in `anchor` when it has one, and in an
    /// anchor of its own otherwise.
    pub(in crate::text) fn follow(
        held: &mut Option<Self>,
        anchor: Option<&SubtreeAnchor>,
        ctx: &dyn LifecycleContext,
    ) {
        let Some((registry, color, host)) = SelectionScope::registry_of(ctx) else {
            if let Some(left) = held.take() {
                left.leave();
            }
            return;
        };
        if let Some(membership) = held {
            membership.color = color;
            let stands_elsewhere = membership.entry.host.replace(host.clone()) != host;
            if !Rc::ptr_eq(&membership.registry, &registry) {
                let left = std::mem::replace(&mut membership.registry, registry);
                let mut failure = FirstPanic::new();
                failure.contain(|| left.unregister(&membership.entry));
                failure.contain(|| membership.registry.register(&membership.entry));
                failure.resume();
            } else if stands_elsewhere {
                let moved = TextsChange::Moved(&membership.entry.anchor);
                membership.registry.tell(moved);
            }
            return;
        }
        let entry = Rc::new(SelectableEntry {
            anchor: SemanticsAnchor::new(),
            text: RefCell::new(Rc::from("")),
            placeholders: RefCell::default(),
            host: RefCell::new(host),
            subtree: anchor.cloned().unwrap_or_default(),
            part: RefCell::new(None),
            handles: Cell::new((None, None)),
            rebuild: RefCell::new(Some(ctx.rebuild_handle())),
        });
        // Held first, so a text whose area fails to take it still leaves it.
        let membership = held.insert(Self {
            entry,
            registry,
            color,
        });
        membership.registry.register(&membership.entry);
    }

    /// Leaves the area. Its registry may be read while the text goes, so the
    /// entry gives up its rebuild handle first.
    pub(in crate::text) fn leave(self) {
        self.entry.rebuild.borrow_mut().take();
        self.registry.unregister(&self.entry);
    }

    /// Tells the area the text its paragraph displays now, with the byte of each placeholder in
    /// it and the ordinal of each one a widget fills.
    pub(in crate::text) fn set_text(
        &self,
        text: Rc<str>,
        placeholders: Vec<(usize, Option<PlaceholderOrdinal>)>,
    ) {
        let old = self.entry.text.replace(text);
        let is_other = *old != **self.entry.text.borrow();
        let hosted = |placeholders: &[(usize, Option<PlaceholderOrdinal>)]| {
            placeholders.iter().any(|(_, ordinal)| ordinal.is_some())
        };
        let hosts = hosted(&placeholders);
        let hosted_before = hosted(&self.entry.placeholders.replace(placeholders));
        self.registry.text_replaced(&self.entry, &old);
        if is_other && (hosts || hosted_before) {
            self.registry.tell(TextsChange::Reworded);
        }
    }

    /// `child`, the widget at `ordinal` among this text's words, with the texts in it told that
    /// they stand there.
    pub(in crate::text) fn host(&self, ordinal: PlaceholderOrdinal, child: BoxedView) -> BoxedView {
        SelectionScope {
            data: ScopeData {
                registry: Some(Rc::clone(&self.registry)),
                color: self.color,
                host: Some(InlineHost {
                    text: self.entry.anchor.clone(),
                    ordinal,
                }),
            },
            child,
        }
        .boxed()
    }

    /// The part of the text the selection covers, `None` where it covers
    /// nothing.
    pub(in crate::text) fn highlight(&self) -> Option<Highlight> {
        Some(Highlight {
            range: self.entry.highlighted()?,
            color: self.color,
            handles: self.entry.handles.get(),
        })
    }

    /// The anchor the paragraph declares, which the area's selection names
    /// the text by.
    pub(in crate::text) fn anchor(&self) -> &SemanticsAnchor {
        &self.entry.anchor
    }

    /// Where the area reads the paragraph's id.
    pub(in crate::text) fn subtree(&self) -> &SubtreeAnchor {
        &self.entry.subtree
    }
}

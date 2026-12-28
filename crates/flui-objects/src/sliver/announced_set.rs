//! The set a lazy sliver announces its children as: one node over the children that are built,
//! which counts all there are.

use std::sync::Arc;

use flui_rendering::RenderUpdateImpact;
use flui_semantics::{
    SemanticsCollection, SemanticsCollectionKind, SemanticsConfiguration, SetSize,
};

/// What a lazy sliver tells assistive technology its children are.
#[derive(Clone, Debug)]
pub(super) struct AnnouncedSet {
    kind: SemanticsCollectionKind,
    members: Members,
    label: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Members {
    /// Every item of the sliver.
    Items,
    /// What the sliver was told.
    Declared(SetSize),
    /// The sliver is no set: a node above it says what its children are.
    NoSet,
}

impl AnnouncedSet {
    /// Every item is a member of a set of `kind`, until [`declare`](Self::declare) says otherwise.
    pub(super) const fn of_items(kind: SemanticsCollectionKind) -> Self {
        Self {
            kind,
            members: Members::Items,
            label: None,
        }
    }

    /// Declares how many members the set has, or, with `None`, that there is no set.
    pub(super) fn declare(&mut self, set: Option<SetSize>) -> RenderUpdateImpact {
        let members = set.map_or(Members::NoSet, Members::Declared);
        if self.members == members {
            return RenderUpdateImpact::NONE;
        }
        self.members = members;
        RenderUpdateImpact::SEMANTICS
    }

    /// Names the set.
    pub(super) fn set_label(&mut self, label: Option<&Arc<str>>) -> RenderUpdateImpact {
        if self.label.as_ref() == label {
            return RenderUpdateImpact::NONE;
        }
        self.label = label.cloned();
        if self.members == Members::NoSet {
            RenderUpdateImpact::NONE
        } else {
            RenderUpdateImpact::SEMANTICS
        }
    }

    /// Describes the set to `config`, for a sliver of `items`. What is no set has no node, so its
    /// label is told nobody.
    pub(super) fn describe(&self, items: usize, config: &mut SemanticsConfiguration) {
        let count = match self.members {
            Members::Items => Some(items),
            Members::Declared(size) => size.known(),
            Members::NoSet => return,
        };
        config.set_lazy_collection(SemanticsCollection::new(self.kind, count));
        if let Some(label) = &self.label {
            config.set_label(label.as_ref());
        }
    }
}

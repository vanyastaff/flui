//! Which node the view that edits a field is named for, told to the iOS
//! adapter so VoiceOver follows the field while the keyboard types into it.
//!
//! The text input session knows no semantics node, and the field it edits is
//! the tree's focus. So the view is named for the focus of the latest update
//! the bridge applied, and named again whenever an applied update moves the
//! focus while the view edits: a field focused before or after the keyboard
//! comes up ends up named either way. Pure Rust, so its rules run on every
//! host.

/// What the bridge tells the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkChange<V, N> {
    /// `view` edits the node `N`.
    Name(V, N),
    /// No view edits a field any more.
    Clear,
}

/// The editing view, the focus of the latest applied update, and the node the
/// adapter was last told the view edits.
#[derive(Debug)]
pub(crate) struct TextInputLink<V, N> {
    editing: Option<V>,
    focus: Option<N>,
    named: Option<N>,
}

impl<V, N> Default for TextInputLink<V, N> {
    fn default() -> Self {
        Self {
            editing: None,
            focus: None,
            named: None,
        }
    }
}

impl<V: Clone, N: Copy + Eq> TextInputLink<V, N> {
    /// `view` became the first responder for a field.
    pub(crate) fn began(&mut self, view: V) -> Option<LinkChange<V, N>> {
        self.editing = Some(view);
        self.named = None;
        self.name()
    }

    /// The view stopped editing; a view that never began tells nothing.
    pub(crate) fn ended(&mut self) -> Option<LinkChange<V, N>> {
        self.editing.take()?;
        self.named = None;
        Some(LinkChange::Clear)
    }

    /// An update whose focus is `focus` was applied to the adapter.
    pub(crate) fn applied(&mut self, focus: N) -> Option<LinkChange<V, N>> {
        self.focus = Some(focus);
        self.name()
    }

    /// The editing view named for the focus, when the adapter was told
    /// another node or none.
    fn name(&mut self) -> Option<LinkChange<V, N>> {
        let view = self.editing.clone()?;
        let focus = self.focus?;
        if self.named == Some(focus) {
            return None;
        }
        self.named = Some(focus);
        Some(LinkChange::Name(view, focus))
    }
}

#[cfg(test)]
mod tests {
    use super::{LinkChange, TextInputLink};

    type Link = TextInputLink<&'static str, u64>;

    #[test]
    fn a_view_that_begins_after_the_focus_moved_is_named_for_it() {
        let mut link = Link::default();
        assert_eq!(link.applied(7), None, "no view edits yet");
        assert_eq!(link.began("field"), Some(LinkChange::Name("field", 7)));
        assert_eq!(link.applied(7), None, "the same focus is named once");
    }

    #[test]
    fn a_view_that_begins_before_the_focus_moved_is_named_when_it_moves() {
        let mut link = Link::default();
        assert_eq!(link.began("field"), None, "no update applied yet");
        assert_eq!(link.applied(3), Some(LinkChange::Name("field", 3)));
        assert_eq!(link.applied(9), Some(LinkChange::Name("field", 9)));
    }

    #[test]
    fn ending_clears_once_and_a_new_session_names_again() {
        let mut link = Link::default();
        link.applied(4);
        link.began("field");
        assert_eq!(link.ended(), Some(LinkChange::Clear));
        assert_eq!(
            link.ended(),
            None,
            "a view that is not editing tells nothing"
        );
        assert_eq!(link.applied(5), None, "no view edits after the end");
        assert_eq!(link.began("field"), Some(LinkChange::Name("field", 5)));
    }

    #[test]
    fn a_view_that_begins_again_is_named_again() {
        let mut link = Link::default();
        link.applied(2);
        assert_eq!(link.began("first"), Some(LinkChange::Name("first", 2)));
        assert_eq!(link.began("second"), Some(LinkChange::Name("second", 2)));
    }
}

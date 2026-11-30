//! [`ControlNames`]: the label and identifier a control gives the nodes it forms, held behind
//! one pointer in the control's view.

use std::sync::Arc;

/// The names a control gives the nodes it forms: a label assistive technology announces and an
/// identifier tests and automation select a node by (ADR-0240).
///
/// A selection control or a chip holds one in its view. It is one pointer that most controls
/// leave empty, so naming a control costs its view no inline size and an unnamed one no
/// allocation. A control whose only name is an identifier (the buttons, the text field) holds
/// that `Arc<str>` itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ControlNames(Option<Box<Names>>);

#[derive(Clone, Debug, Default, PartialEq)]
struct Names {
    label: Option<String>,
    identifier: Option<Arc<str>>,
}

impl ControlNames {
    /// The label of the node the control names with it: its own for a selection control, its
    /// delete button's for a chip.
    pub(crate) fn label(&self) -> Option<&str> {
        self.0.as_deref().and_then(|names| names.label.as_deref())
    }

    /// The identifier of the control's own node.
    pub(crate) fn identifier(&self) -> Option<Arc<str>> {
        self.0.as_deref().and_then(|names| names.identifier.clone())
    }

    /// Names the node with `label`.
    pub(crate) fn set_label(&mut self, label: impl Into<String>) {
        self.0.get_or_insert_with(Box::default).label = Some(label.into());
    }

    /// Gives the control's own node `identifier`.
    pub(crate) fn set_identifier(&mut self, identifier: impl Into<Arc<str>>) {
        self.0.get_or_insert_with(Box::default).identifier = Some(identifier.into());
    }
}

//! [`ControlNames`]: the label and identifier a control gives the nodes it forms, held behind
//! one pointer in the control's view.

use std::sync::Arc;

/// The names a control gives the nodes it forms: a label assistive technology announces and an
/// identifier tests and automation select a node by (ADR-0240). A view holds them as
/// `Option<Box<ControlNames>>`, one pointer that most controls leave empty, so naming a control
/// costs its view no inline size and an unnamed one no allocation.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ControlNames {
    /// The label of the node the control names with it: its own for a `Switch` or a `Radio`,
    /// its delete button's for a chip.
    pub(crate) label: Option<String>,
    /// The identifier of the control's own node.
    pub(crate) identifier: Option<Arc<str>>,
}

impl ControlNames {
    /// The names in `names`, made empty first when it holds none.
    pub(crate) fn of(names: &mut Option<Box<Self>>) -> &mut Self {
        names.get_or_insert_with(Box::default)
    }

    /// The label in `names`, if any.
    pub(crate) fn label(names: Option<&Self>) -> Option<&str> {
        names.and_then(|names| names.label.as_deref())
    }

    /// The identifier in `names`, if any.
    pub(crate) fn identifier(names: Option<&Self>) -> Option<Arc<str>> {
        names.and_then(|names| names.identifier.clone())
    }
}

//! Specialized parent data types - Table layouts.

use super::ParentData;

/// Where a `Table`/`RenderTable` cell should be placed vertically within its
/// row's resolved height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the table layout places a cell by each alignment, and a `_` arm would misplace a new one"
)]
pub enum TableCellVerticalAlignment {
    /// Align to the top of the row.
    #[default]
    Top,

    /// Center content vertically within the row.
    Middle,

    /// Align content to the bottom of the row.
    Bottom,

    /// Stretch content to fill the entire row height.
    Fill,

    /// Align content based on text baseline.
    ///
    /// Useful when mixing text of different sizes in a row. A cell with no baseline of its own, such
    /// as an image, stands on the line with its bottom edge. In a table that names no text baseline
    /// these cells stand at the top.
    Baseline,

    /// Stretch content to fill the entire row height, and have the row at least as high as the content.
    ///
    /// The cell is asked how high it is before it is laid out, where a [`Fill`](Self::Fill) cell adds
    /// nothing to its row: a row of `Fill` cells alone has no height. A cell that cannot be asked, such as
    /// one that builds its content at layout, adds nothing either.
    IntrinsicHeight,
}

/// What a table is told of one of its cells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TableCellParentData {
    /// How the cell stands in its row, or `None` for the way the table puts its cells.
    pub vertical_alignment: Option<TableCellVerticalAlignment>,
}

impl TableCellParentData {
    /// A cell that stands in its row as the table puts it.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            vertical_alignment: None,
        }
    }

    /// The same cell, put in its row by `alignment`.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: TableCellVerticalAlignment) -> Self {
        self.vertical_alignment = Some(alignment);
        self
    }
}

impl ParentData for TableCellParentData {
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        if let Some(alignment) = &self.vertical_alignment {
            out.field("parent.vertical_alignment", alignment);
        }
    }
}

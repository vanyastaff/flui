### Fixed

- A row of a list of more than 16 that changed places in a frame whose layout of the list failed is drawn, where the list skipped it by the place of the row it had changed with.
- Tables that share a `ColumnContent`: a cell that answers a width no column can have (infinite, or past 2⁵³) takes no width from the other rows of its table.

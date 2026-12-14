### Changed

- A layout pass in `flui-rendering` that meets a clean node under the constraints it was laid out with no longer copies that node's child list before serving its cached size, so a relayout that passes a wide node (a column of 3 000 cards beside a text field being typed into) stops costing the node's child count and, past 2 048 children, a fresh allocation for each pass.

### Fixed

- **`flui-objects`**: a `Table` answers the height its rows are laid out in. An `IntrinsicHeight` over a table aligned on its baselines used to be too short for it, and one over a table with a cell that fills its row could be too tall.

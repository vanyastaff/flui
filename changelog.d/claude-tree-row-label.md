### Added

- `TreeSliver::row_label` in `flui-widgets` names each row's tree item, for
  rows whose content is a control, such as a button, that keeps the row's
  text for itself. With it, a tree whose rows are buttons can announce which
  row is selected through `TreeSliver::selected`.

### Fixed

- The inspector's tree pane announces the chosen row as the selected tree
  item, by its node's name. Before, only its colour showed which row was
  chosen.

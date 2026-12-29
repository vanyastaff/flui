### Changed

- **`flui-engine`**: the backdrop filters of one `BackdropGroup` that run one filter near each other share one
  blur over their common box. A page of 24 glass cards takes one blur, not 24. A group no longer copies the whole
  surface, and filters far apart keep a blur each.

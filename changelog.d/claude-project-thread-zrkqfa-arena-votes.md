### Fixed

- **`flui-interaction`**: a `RequireFailure` fallback that asked for a contact takes it at the next
  frame once its preferred recognizer is dropped, not only when the pointer goes up. A recognizer in
  the second branch of a `SequencedBranch` can refuse or ask for the contact after the hold won it,
  up to the hand-off, and hears that it lost when the window closes before one. Hover freezes under a
  drag that a long press handed its contact to.

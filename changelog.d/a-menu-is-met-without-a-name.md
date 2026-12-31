### Fixed

- **`Semantics`**: a node that has a context menu, a `GestureDetector` with a long press among them, and neither a role
  nor a label is a group, which readers and agents meet. It was looked through, and the menu with it. Where such a node
  is tapped too, the audit at the end of a `Tester` test asks it for a name and a key: give it a label and a `Focus`.
- **`PageView`**: a pager whose pages are all in sight offers no turn to assistive technology and the menu.

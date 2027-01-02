### Added

- **`flui`**, **`flui-view`**, **`flui-macros`**: `#[component]` writes a view as one function. Its
  parameters are the view's fields, a parameter marked `#[state(..)]` is state made once, and its body
  is `build`. `flui create`, the examples and the book use it; the traits stay for a state with
  lifecycle hooks
  ([ADR-0649](/docs/adr/ADR-0649-a-view-is-written-as-one-function-and-its-state-stands-in-the-signature.md)).

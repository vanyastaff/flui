### Changed

- **`flui-animation`**: a value listener of an `AnimationController` is notified when
  `Animation::is_animating` changes, as when the value changes: a run's start from rest, `stop`
  and a settle at the call that ends a run now notify with the value unchanged. Disposal calls no
  listener. A listener that acts on every notification compares what it reads with what it last
  saw
  ([ADR-0425](/docs/adr/ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)).
- **`flui-widgets`**: `Dismissible::on_resize` is called for each frame that advances the resize
  collapse, and no longer for the collapse's sample at progress 0.

### Changed

- **`flui-engine`**: rectangle, rounded rectangle and superellipse fills, lines parallel to an
  axis with butt or square caps, and rectangle and rounded clips put each edge on the nearest
  device pixel boundary under a translation and a positive axis-aligned scale, so two boxes that
  meet at a fractional offset share one boundary and an edge has no anti-aliased fringe there
  ([ADR-0425](/docs/adr/ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §1, §4). A fill or clip thinner than a device pixel, or under a rotation, skew or reflection,
  keeps its coverage.
- **`flui-engine`**, **`flui-layer`**: a translation a `TransformLayer` states as moving is drawn in
  whole device pixels over the grid its content fits in at rest, so a sliding box keeps its device
  size on every frame and its recording replays; the scene widens damage and culling under a
  moving transform by one device pixel (ADR-0425 §3).

### Fixed

- **`flui-engine`**: two clipped or decorated slivers that meet inside a device row at a
  fractional scroll offset no longer leave a seam that blends in the backdrop
  (flutter/flutter#129870, flutter/flutter#166822).

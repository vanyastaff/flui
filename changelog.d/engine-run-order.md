### Changed

- `flui-engine`: draws of one kind that lie apart are drawn together also in content that holds
  images and paths, so a list of twelve cards with a picture and an icon each takes 8 draw calls
  where it took 87
  ([ADR-0488](/docs/adr/ADR-0488-a-sealed-segment-draws-each-run-with-the-last-of-its-kind-when-it-meets-no-draw-between-them.md)).

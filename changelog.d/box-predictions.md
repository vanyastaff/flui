### Added

- `flui_rendering::testing::check_predictions` and `BoxQueryRun::check_predictions` (the
  `testing` feature): every box of a tree whose layout is current is asked its intrinsic sizes,
  its dry layout and its dry baseline again at the constraints of its layout, with queries that
  read and write no layout cache and record no layout poison. The disagreements are returned as
  `Mispredictions`, each a `BoxMisprediction` naming the box, its kind and the `Misprediction`;
  a question the box failed names its `Question`.

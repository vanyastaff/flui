### Added

- `flui_rendering::testing::check_predictions` and `BoxQueryRun::check_predictions`: every
  laid-out box of a tree is asked its intrinsic sizes, its dry layout and its dry baseline again at
  the constraints of its layout, with queries that read and write no layout cache, and each answer
  that disagrees with the layout is returned as a `Misprediction` naming the box.

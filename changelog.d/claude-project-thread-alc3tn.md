### Fixed

- **`flui-rendering`**: a layout walk records each baseline read across a relayout boundary
  straight into the pipeline owner's record instead of collecting the walk's reads in a list of
  its own, so a relayout over a settled tree allocates nothing for them; a resize of the 3000-row
  dashboard allocated 31 MB more for these lists than before the reads were recorded
  ([ADR-0433](/docs/adr/ADR-0433-a-live-baseline-read-is-a-layout-dependency-of-its-reader.md)).

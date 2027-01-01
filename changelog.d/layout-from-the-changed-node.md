### Changed

- **`flui-rendering`**: a layout begins at the render object that changed and ends at the first one whose size stays, in place of laying out its whole relayout boundary. A number that changes in one row of a column of 3000 takes some 45 µs a frame in place of 1600 ([ADR-0643](/docs/adr/ADR-0643-a-layout-begins-at-the-changed-node-and-ends-where-a-size-stays.md)).

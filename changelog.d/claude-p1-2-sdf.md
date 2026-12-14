### Changed

- **`flui-engine`**: a uniform rounded `BoxDecoration` border, a concentric `draw_drrect` and a
  solid stroked rounded rectangle with circular corners draw as one analytic rounded-box instance
  instead of a Lyon mesh, and early-Z batches the translucent families of a segment in a
  topological order of their overlaps, so 100 outlined Material cards draw in at most four calls
  with no tessellation; arcs read a rounded clip from the clip table
  ([ADR-0427](/docs/adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)).

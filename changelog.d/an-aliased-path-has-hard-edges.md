### Fixed

- **`flui-engine`**: a path whose paint turns anti-aliasing off has whole pixels at its edge, where four samples softened it. A path leaned past 30 degrees or drawn in a mode such as `BlendMode::Plus` keeps the soft edge. Two such paths that meet along a line leave no seam and no darker line, with or without `Paint::shares_edges`.

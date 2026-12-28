### Fixed

- **`flui-engine`**: a path whose paint turns anti-aliasing off has whole pixels at its edge in every frame. Four samples softened it before. Two such paths that meet along a line leave no seam and no darker line, with or without `Paint::shares_edges`.

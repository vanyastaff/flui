### Changed

- `Path::op` in `flui-painting` finds the vertices near each edge and the edges near each midpoint through a two-dimensional box tree instead of pruning by x alone, so dense shapes whose crossings share x ranges (two crossed 48-tooth combs: 89 ms to 37 ms) no longer pay for every vertex and edge in each edge's column; results are unchanged.

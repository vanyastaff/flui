### Changed

- **`flui-painting`**: `EnvironmentMap::try_from_equirect` takes about half the time (a panorama
  1024 pixels wide: 238 ms before, 124 ms now) and `Mesh3d` builds its search tree a third faster.
  What a surface reflects and what a ray meets stay the same.

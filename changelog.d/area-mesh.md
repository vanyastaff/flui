### Added

- `flui-painting`: `AreaMesh`, areas with holes cut into triangles once, on any thread, that stay on the GPU while
  they are drawn, and `Canvas::draw_area_mesh`, which fills them with a colour given at each draw. The water and the
  buildings of a map are moved, zoomed and recoloured without a point cut or uploaded again (ADR-0623).
  `AreaMeshBuilder::within` cuts them to a tile, with no line where two tiles meet.

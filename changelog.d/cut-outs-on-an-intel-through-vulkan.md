### Fixed

- **`flui-engine`**: a 3D scene with a cut-out (`AlphaMode::Cutout`) no longer ends the program on an Intel card under
  Windows through Vulkan. The driver failed on a sample mask that naga writes against the rules of Vulkan, so it is
  given the alpha that OpenGL is ([ADR-0619](/docs/adr/ADR-0619-a-cut-out-names-the-samples-it-covers-each-by-where-it-lies.md)).

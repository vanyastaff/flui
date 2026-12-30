### Fixed

- **`flui-painting`**: the pictures of a `.glb` or a `.gltf` take at most 2 GiB decoded together, 1 GiB on a target of
  32 bits, and those past it are left out. A small file could name one picture hundreds of times.

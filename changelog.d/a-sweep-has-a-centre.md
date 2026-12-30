### Fixed

- **`flui-engine`**: a sweep gradient whose centre lies on the centre of a pixel draws that pixel on
  Direct3D, which left it empty.
- **`flui-engine`**: no shader copies a whole struct out of an array it indexes at run time, which drivers of
  Adreno graphics may read wrong: a scene's point and spot lights and an image shader's inputs did.

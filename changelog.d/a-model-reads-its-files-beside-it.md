### Added

- **`flui-painting`**: `ModelFile3d` reads a `.gltf` and the files beside it. `needed` names the buffers and the
  pictures, each by a path that stays in the folder of the file, or under the root `try_new_in` has it
  stand in, `bring` takes the bytes of one from wherever the application has them, and `model` and `scene`
  read what `Model3d::from_glb_bytes` and
  `Scene3d::from_glb_bytes` do
  ([ADR-0614](/docs/adr/ADR-0614-a-gltf-file-names-the-files-it-needs-and-the-application-brings-them.md)).
- **`flui-painting`**: a `.glb` may hold a buffer or a picture as a `data:` URL in base64.

### Fixed

- **`flui-painting`**: a `.glb` whose first buffer names another file is refused. It was read from the binary chunk,
  which is not that buffer.

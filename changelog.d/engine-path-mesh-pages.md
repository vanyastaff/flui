### Changed

- **`flui-engine`**: a frame that draws its paths from triangles, because it has too many edges for tiles,
  keeps the triangles of the shapes it draws again on the GPU from 16 vertices on, in buffers many shapes
  share, where a shape with few copies was placed on the processor in every frame. From the third frame on
  384 icons, no two alike, upload 15 KB in place of 2.4 MB
  ([ADR-0515](/docs/adr/ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md),
  [ADR-0466](/docs/adr/ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)).

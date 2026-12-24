### Changed

- **`flui-engine`**: a frame that draws its paths from triangles, because it has too many edges for tiles,
  keeps the triangles of every shape of 16 vertices or more on the GPU from the second frame on, in buffers
  many shapes share. A frame of 384 icons, no two alike, uploads 15 KB where it uploaded 2.4 MB
  ([ADR-0515](/docs/adr/ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md),
  [ADR-0466](/docs/adr/ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md)).

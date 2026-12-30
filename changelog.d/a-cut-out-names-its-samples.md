### Fixed

- Two 3D cut-outs (`AlphaMode::Cutout`) that meet along an edge no longer show what is behind them in the pixels between, at four samples. On OpenGL and WebGL2 they still may.
- A 3D cut-out covers the same samples of a pixel on every device but one that draws by OpenGL or WebGL2. A device chose them itself, and on an Adreno phone far leaves kept half of their area.

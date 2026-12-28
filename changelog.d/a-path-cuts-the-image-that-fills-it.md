### Changed

- **`flui-engine`**: `ProgramDraws::mesh` and `ProgramDraws::stroked_mesh` ask for the pipeline of a path drawn as tiles beside that of its triangles (ADR-0555).
- **`flui-painting`**: `FragmentProgram::try_new` refuses a program that declares `shapeCoverage`, `vs_tiles`, `path_sheet` or one of the `path…` and `PATH_…` names of the engine's path tiles, listed in its reserved names.

### Fixed

- **`flui-engine`**: a path, an oval, a stroke or a sector filled by `Shader::image` or a fragment program has the smoothed edge the same shape has in a colour, and its stroke opens no pass of its own.

### Fixed
- `flui-engine`: a frame a limit refuses gives its recorded buffers back, and so does a group, an image filter, a mesh surface or a display list left out while its frame is recorded. The painter keeps up to 32 segments and as many path shadows for the frames after, which then record into them without asking the heap for new ones.

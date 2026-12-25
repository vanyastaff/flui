### Fixed
- `flui-engine`: a frame a limit refuses gives its recorded buffers back, so the next frame records without asking the heap for new ones; so does a 3D scene whose kept image is shown, for the live surfaces it draws from.

### Changed

- `flui-objects`, `flui-engine`: a viewport lays its content out at a whole device pixel of its scroll offset, while the offset itself, its metrics and the physics stay exact (ADR-0425 §6). A row keeps its device height through a fling at a fractional ratio, and the engine replays the rows it recorded where it recorded every visible one again in each frame.

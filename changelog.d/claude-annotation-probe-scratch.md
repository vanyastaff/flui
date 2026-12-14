### Added

- `SceneVersion::find_annotation_with` and `AnnotationScratch` (flui-layer): an annotation probe made every frame keeps its working vector between frames. The runtime's system-bar style probe uses it, so a frame whose boundary holds more than 32 effects (a list of `GeometryObserver` rows under a spinner) no longer asks the heap for memory to find the style.

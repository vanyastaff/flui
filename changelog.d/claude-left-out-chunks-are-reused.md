### Changed

- `SceneWriter::truncate` in `flui-layer` drops what a `ContentBuilder` took since a mark and keeps each paint run it drops that nothing else holds as a spare chunk (one that holds a value of the application's goes to the scene's owner, which drops it once the pipeline is free), and the painter in `flui-rendering` leaves out a subtree a clip hides all of through it, so the next run of the same frame records into that chunk's buffers instead of allocating.

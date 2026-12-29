### Changed

- **`flui-layer`**: a frame no longer resolves a follower when it changed nothing over the follower or
  its leader; one under another follower or beside a second leader of its link is still resolved.
  `SceneVersion::find_annotation` reads the annotated regions and the effects over them, not the whole
  scene. A spinner over three hundred rows, each under a `GeometryObserver`, costs what it costs over a
  hundred: 111 thousand instructions a frame in place of 199 thousand (callgrind, release).

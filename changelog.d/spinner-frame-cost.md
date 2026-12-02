### Fixed

- A frame no longer walks every painted run of the scene to find the system chrome's style:
  `SceneVersion::find_annotation` reads only effects and slots and allocates nothing. A spinner
  over 1 000 labelled rows had asked the heap for about 97 KB a frame, nine times what it asked
  over 100.

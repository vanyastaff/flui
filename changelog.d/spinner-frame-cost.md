### Fixed

- A frame no longer walks every painted run of the scene to find the system chrome's style:
  `SceneVersion::find_annotation` reads only effects and slots, and allocates nothing for a
  boundary of up to 32 effects. A spinner over 1 000 labelled rows without boundaries of their own
  had asked the heap for a buffer of each row's runs on every frame.

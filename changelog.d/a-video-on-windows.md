### Added

- **`flui-video`**: a video plays on Windows, by the system's Media Foundation: files, addresses and HLS streams, drawn by the graphics card into a buffer
  the window shows as it is. An application with the feature `video` also starts on an edition of Windows without its media features, where a video is
  refused with `NotOnThisDevice`
  ([ADR-0604](/docs/adr/ADR-0604-a-video-is-an-object-the-application-holds-the-system-plays-it-and-its-position-is-an-anchor.md)).
- **`flui-platform`**: `testing::video_conformance` runs one table over a real player of videos, on what a `VideoHost` gives it.

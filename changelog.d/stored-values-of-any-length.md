### Added

- `StoredVersionBuilder` gives the `StoredVersion` of a value a `Storage` reads a piece at a time.
- **`flui-foundation`**: `durable::sync_file` and `durable::sync_folder` put a file's contents and the names
  in a folder on the disk.

### Fixed

- On macOS and iOS a file saved through the save dialog, or a value stored, on a network share that refuses
  Apple's full sync (SMB) no longer fails: it is synced as the share can.
- On a desktop or a phone `copy_aside` and a write based on a version no longer hold the stored value whole
  in memory, and a pipe put in the value's place no longer makes them wait for ever: they answer
  `Inaccessible`, as a read does. A value another process holds a lease on answers `Busy`.
- What a killed write left in the storage directory is removed by a later write whatever its mode: the
  application's first, or one a minute after it for a file too young by then. It stayed for ever in an
  application that writes only with `WriteMode::Replace`. A write slower than a minute no longer loses its
  file to another process's sweep. On a file system without locks nothing is removed.
- A copy `copy_aside` was killed in the middle of is not left under the copy's name. On Android, and on a file
  system without hard links, an empty file still can be.
- A file saved through the save dialog keeps its new contents through a power loss right after the save on
  Unix, and so does the first value stored in a new directory: the folders are synced after the names in them
  change.

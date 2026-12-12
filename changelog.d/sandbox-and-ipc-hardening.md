### Security

- Flatpak manifest relative entries (`~`, `xdg-run`, `xdg-<folder>`) and XDG `user-dirs.dirs` `$HOME/…` entries reject subpaths that reset the root (`~//etc`, `$HOME//etc`), climb, or carry non-normal path components; `user-dirs.dirs` also validates UTF-8 per entry without lossy replacement and refuses non-regular nodes such as FIFOs unopened.
- macOS document launches resolve the opened descriptor's path to a file reference URL while verifying that the path still names the open descriptor's inode before handing the URL to Launch Services.
- Unix agent and CLI sockets verify that their parent is a real `0700` directory owned by the current effective user before binding, and `flui` stages session credential files in uniquely named `create_new` siblings with a protected current-user DACL on Windows and `0600` permissions on Unix.

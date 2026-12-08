### Fixed

- **`flui-system`**: on Windows, a shell request (an open, a launch, a trash) whose thread ran past its deadline now refuses its caller as documented. Before, a caller whose thread had already started heard the late answer, or nothing if the thread never returned. A request refused before its thread started no longer runs its work. A shortcut binding's end now answers every `next()` still waiting, not only the first.

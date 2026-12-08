### Fixed

- **`flui-system`**: a Windows shell request whose thread was abandoned after `ShellThreads::ABANDON_AFTER` now refuses its caller as documented. Before, the caller got the late answer instead. A shortcut binding's end now answers every `next()` still waiting, not only the first.

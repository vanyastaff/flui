### Fixed

- On Windows, a jump list change no longer leaves the shell's list session open when a task's shell link cannot be made (the tasks are now built before the session opens) or when `AddUserTasks` or `CommitList` fails or panics (the session is abandoned with `AbortList`).

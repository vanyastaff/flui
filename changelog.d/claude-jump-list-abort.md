### Fixed

- On Windows, a jump list change that fails after the shell opened its list session (a task's shell link, `AddUserTasks` or `CommitList` failing, or a panic) now abandons the session with `AbortList` instead of leaving it open.

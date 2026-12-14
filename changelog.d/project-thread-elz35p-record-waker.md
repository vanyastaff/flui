### Fixed

- A development agent's native recording no longer drops its reader's waker while the native journal's fan-out is locked, and the agent's window list no longer drops a closed window's port while its registry is locked. A waker or port whose `Drop` called back into either could deadlock.

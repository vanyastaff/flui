### Fixed

- A back button in a `#[nest]` run agrees with a system Back. `PageHandle::can_pop` is `true` on the run's bottom page while a page lies below its shell, and that page's `maybe_pop`, `pop` and `pop_with` then take the shell with it. On the shell page `can_pop`, the pops and the edge swipe act on the run's top entry, and take the shell only with the last one; before, a pop of the shell page dropped every entry of the run (ADR-0443 §2).
- A system Back over an entry of a run that no `Outlet` had placed takes that entry alone, not the shell.

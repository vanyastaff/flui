### Fixed

- A back button in a `#[nest]` run agrees with a system Back. `PageHandle::can_pop` is `true` on the run's bottom page while a page lies below its shell, and that page's `maybe_pop`, `pop` and `pop_with` then take the shell with it. On the shell page `can_pop` and the pops act on the run's top entry, and take the shell only with the last one; before, a pop of the shell page dropped every entry of the run (ADR-0443 §2).
- An edge swipe over a shell takes nothing while its run holds more than one entry, also when the run gained the second one during the swipe, or while a `PopScope` of the run's last page refuses.
- A system Back takes one entry of a run whose `Outlet` is hidden or not mounted, not the shell with every entry; it asks the scopes of a hidden page too, and the window tells its host that it handles that Back.

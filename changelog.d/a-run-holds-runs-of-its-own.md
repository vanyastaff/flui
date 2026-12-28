### Added

- A `#[nest]` variant whose child type has `#[nest]` variants of its own opens a shell inside its shell, to any depth: an `Outlet` in the inner shell shows the inner run's entries, `Router::<C>::of` below it answers a handle of that run, a Back takes one entry and with it the shells it leaves empty, and a deep link opens every level at once. Before, only the outermost shell was shown (ADR-0443 §2).

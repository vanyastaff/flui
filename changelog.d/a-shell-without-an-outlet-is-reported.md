### Added

- The shell of a `#[nest]` run that mounts no `Outlet` by the end of the frame that first lays it out is reported once with `tracing::error!`, naming the variant and its child type: before, the run's pages were on the stack and nothing said why none was shown (ADR-0443 §2).

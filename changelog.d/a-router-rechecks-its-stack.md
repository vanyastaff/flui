### Added

- `RouterHandle::recheck` asks a Router's guard about the entries already on its stack, for an application to call when what the guard reads has changed: after a sign-out the first protected page and every page above it leave, and the Router goes where the guard redirects, or opens on its floor. `Recheck` says which.

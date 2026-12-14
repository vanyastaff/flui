### Fixed

- Bounded concurrent browser-agent relay connections in `flui-cli` to `MAX_CLIENTS` (`8`) with stack-allocated per-turn client snapshots in `agent::browser::relay` and in-place `BTreeMap::retain` turns in `agent::supervisor`, stripped group and world permission bits on bound Unix agent sockets (`mode & 0o077 == 0`) without symlink-following `chmod(2)` or unlinking swapped paths on drop, and capped `proc::output_with_timeout` pipe capture at `8 MiB` per stream while discarding detached grandchild writes after finish or timeout drop.

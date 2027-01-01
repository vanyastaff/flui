### Changed

- **`flui-runtime`**: the owner's queue holds a window that waits for its installation. `OwnerHost::queue_install` takes the prepared install with its native half (`NativeInstall`), which the owner commits or cancels once, and a committed one is settled by its `InstallReceipt`. A refusal returns both halves (`RefusedQueuedInstall`). Every method of `OwnerEffects` is required ([ADR-0635](/docs/adr/ADR-0635-a-window-being-installed-is-a-value-the-owners-queue-holds-and-the-tests-have-one-host.md)).

### Removed

- **`flui-runtime`**: `InstallToken`, `RefusedInstallToken`, `PreparedInstall::take_delivery`, and `commit_install`, `finish_install` and `cancel_install` of `OwnerEffects`.

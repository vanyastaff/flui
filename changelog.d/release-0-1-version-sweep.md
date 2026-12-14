### Changed

- **Single `0.1` release train (`0.1.0-dev`):** Switched `[workspace.package].version` and all internal crate-to-crate pins from `0.2.0-dev` to `0.1.0-dev`, set `flui-cli` to `0.1.1-dev` (since `flui-cli 0.1.0` is already published on crates.io), and exposed `flui_protocol::TRAIN_VERSION` so `flui create` targets the `0.1.0` framework train even from a patch-bumped CLI.

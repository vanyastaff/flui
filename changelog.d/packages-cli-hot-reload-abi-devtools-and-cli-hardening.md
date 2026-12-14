### Fixed

- Used `saturating_duration_since` in `TimelineInner::start_event` and `saturating_add` plus `FxHashMap` process/thread indexing in `Timeline::export_chrome_trace` (`flui-devtools`).
- Skipped XML comments, CDATA, and processing instructions and matched `<manifest>`/`<application>` start tags in `manifest_for_aapt2`, and parsed bracketed IPv6 authorities before splitting ports in `loopback_address` (`flui-cli`).
- Guarded negative, non-finite, and overflowing handle heights in `CupertinoHandles::anchor` (`flui-cupertino`).
- Fixed Windows `Debug`-escaped path comparison in `crates/flui-cli/tests/cli_test.rs`.

### Changed

- Replaced per-frame `Vec` allocation in `LinearWavePainter::paint` with a stack-allocated two-span buffer (`flui-material`).

### Changed

- `ReloadOutcome::Reassembled` in `flui-view` is the application's outcome of a version: the reload loop reports it once, when every UI runtime that reassembled to the version ended the frame after, naming in `behind` what any of them left behind, each view type once. Its `runtime` field and the `runtime` argument of `ReloadOutcome::reassembled` are gone. `flui run` names the view types every window left behind, not only the first window's (ADR-0394 §4).

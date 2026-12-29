### Changed

- **`flui-rendering`**: `SemanticsClip::ScrollCache` names its `bounds` and the axis it scrolls (`along`).
  `PipelineOwner::revealed_size` answers how much of an element a pointer reaches once it is scrolled into view.
- **`flui-semantics`**: `SemanticsOwner::audit_target_size` asks its caller for that size.
- **`flui-protocol`**: a `DialogAnswer` whose files hold more than `MAX_ANSWER_BYTES` together is refused as it is
  read, before the bytes past it are decoded.

### Fixed

- **`flui-runtime`**: `audit.screen`'s rule `target_size` finds a small control inside a scroll view. It took the
  scroll view itself for a large control around it and judged nothing there.
- **`flui-runtime`**: `target_size` no longer judges a control by the part a scroll view or a pinned header leaves
  of it now.
- **`flui-system`**: a client's reply with paths a dialog cannot have (a second one, a relative one, a filter it does
  not offer) is refused before the disk is looked at.
- **`flui-driver`**: an exploration charges a dialog to the step that opened it when that step was not waited for
  too, not to the one after it.

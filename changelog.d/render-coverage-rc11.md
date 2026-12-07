### Added

- `SliverFloatingHeader` in `flui-widgets`: a sliver header at its child's extent that scrolls
  away with the content and returns, by the distance scrolled, as soon as the content scrolls
  back, below a preceding pinned sliver too. When a user scroll ends with it partly shown it
  snaps open if more than half shows and hides otherwise, over 300 ms on an ease curve that
  `.snap_configuration(FloatingHeaderSnapConfiguration)` replaces; a new scroll stops the snap.
  `.snap_mode(FloatingHeaderSnapMode::Scroll)` makes the returning header push the content after
  it instead of painting over it. Its child reads `HeaderFrame::of(ctx)`: a minimum of zero, the
  child's extent and whether content is scrolled under it. Its render object is
  `RenderSliverFloatingHeader` in `flui-objects`.

### Changed

- A scrollable that takes the remainder of a nested scrollable's user scroll now marks its
  position as scrolling, in the user's direction, until the scroll ends: its activity listeners
  (a floating header's return and snap, a scroll listener) hear the remainder as they hear a
  drag of the scrollable itself.
- `SnapCommand`, `SnapAction` and `FloatingHeaderSnapConfiguration` in `flui-objects` are shared
  by the floating persistent headers and `RenderSliverFloatingHeader`; their paths from
  `flui_objects` are unchanged. A settle of `RenderSliverFloatingHeader` snaps by how much of
  the header shows, where the floating persistent headers snap by the direction of the scroll
  that ended.
- An assistive action on an `AnchoredDrag` ends its scroll activity after the frame that lays
  the move out, as an assistive action on any scroll view does, instead of at once.

### Removed

- `maybe_stop_snap_animation` on the floating persistent header render objects in `flui-objects`,
  whose only caller was their own `apply_snap_command`: a command with `SnapAction::Stop` stops a
  snap.

### Fixed

- A floating header above a box holding a scrollable list stayed hidden when a drag toward the
  start on the list, at the list's start, scrolled the outer view back: the outer position
  reported no user direction for a nested scroll's remainder.
- A snap policy, a physics or its simulation that panicked while a release of a scroll view's
  own drag started its run left the scroll view's position reporting that it scrolled after the
  scroll had ended; the release now comes to rest, ends the scroll and then resumes the panic.
- An activity listener that panicked as a key, an assistive action or a reveal started a scroll,
  or as such a step stopped a running fling, unwound before the step: the view did not move and
  its position reported a scroll that never ended. The step now moves the view and ends its
  scroll, then resumes the panic.
- A run that carried a user's scroll on reported a direction of its own: a spring started at
  zero velocity (after a lift at rest, after a press that caught a run, after a key) reported
  `Forward`, and a run rebuilt for new content extents reported its spring's direction,
  whichever way the user had scrolled. Such runs now report the direction the user last
  scrolled in.
- A key or an assistive action that moved a scroll view without a run of its own ended the
  scroll after its frame even when a run had started before that frame (a wheel notch's easing,
  a programmatic animation), so the run moved the view while its position reported no scroll.
  Such a step now ends the scroll after its frame only when no run carries it on, as a wheel
  pulse's step did.
- A key, a wheel notch or an assistive action taken while a finger dragged a scroll view ended
  the scroll after its frame, so the drag moved the view while its position reported no scroll.
  Such a step now ends the scroll only when nothing holds or moves the view.
- A floating persistent header moved into another scroll view during a drag kept the direction
  and the scrolling state of the view it left, and snapped by them when the new view ended a
  programmatic scroll. It now starts from the state of the view it is in.
- A scroll view handed the settle of a nested scroll view within one sequence (an inner snap's
  spring running against the user's last drag) reported the spring's direction, so a floating
  header above it turned the other way. It now reports the direction the user last scrolled in.

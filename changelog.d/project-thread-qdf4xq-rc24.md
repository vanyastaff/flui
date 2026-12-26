### Added

- **`flui-rendering`**: `flui_rendering::lazy`, through which a render object states the children
  it wants and the ones it keeps. A `LazyDemand<K>` it holds is written by one pass of its layout
  (`LayoutContext::demand_pass`, `DemandPass::want`) and committed whole with the region the pass
  keeps (`LayoutContext::retain`); a layout that fails or panics before that leaves the last demand
  as it was. The key is a type: an index with its `IndexBand`, or a `CellIndex` with its
  `CellRegion`, which no viewport uses yet. A demand names at most `MAX_ABSENT_KEYS`, a million,
  absent children.
  `parent_data::LazySlot` is the position of a lazy child as its host states it, read back with
  `lazy_slot_of`, and `SliverSlot` is ordered
  ([ADR-0453](/docs/adr/ADR-0453-lazy-children-are-requested-by-a-typed-key.md)).
- **`flui-view`**: `element::LazyRender`, what a host asks of a lazy render object of any key, with
  `LazyMultiBoxRender` over it for a multi-box sliver, and the `ItemBuilder<K>` and `FindKey<K>` a
  host takes from its view.
- **`flui-view`** (`testing`): `lazy_page::LazyPage` drives a page of lazy slivers one layout pass or
  one service at a time, and `lazy_window::lazy_window` is a sliver whose region the test states.

### Changed

- **`flui-view`**: a lazy host builds at most 1,000 children in one service, so a window that lacks
  more fills over several passes of its frame, and one that lacks more than 6,000 over several
  frames, each of which lays out and paints every child built so far.
- **`flui-view`**: `ElementNode::slot()` is 0 for a child of a lazy host, and so is the `slot` an
  observer or a recovered panic reports for it. Its position is the host's: `lazy_slot_of(child)`
  of the host's element, and `lazy_slot` in `RecoveredAt::Substituted`. `RecoveredAt::LazyDelegate`
  holds that `LazySlot` in place of an index.
- **`flui-view`**: `ElementBase::hosts_sparse_children` is `hosts_lazy_children`, and
  `LifecycleHook::LazyIndexLookup` is `LazyKeyLookup`.
- **`flui-objects`**: the lazy slivers show their demand as `demand` and `demand_mut`, and take the
  children to keep outside their window as `set_pinned(&[usize])`.

### Removed

- **`flui-rendering`**: `request_child_build` and `emit_retain_band` of the sliver layout context,
  and `PipelineOwner::take_pending_child_requests` and `take_pending_retain_bands`. State a demand:
  `demand_pass`, `want`, `retain`; a host finds the objects with one through
  `copy_pending_lazy_hosts` and tells `settle_lazy_host` when it is met.
- **`flui-view`**: `ElementBase::sliver_slot_for_child`: ask the host for a child's position,
  `lazy_slot_of(child)`. `LazyMultiBoxRender::set_pinned_indices` and `kept_outside_band` are
  `LazyRender::set_pinned` and `IndexBand::keeping`.
- **`flui-objects`**: `set_pinned_indices` and `kept_outside_band` of the lazy slivers, in favour of
  `set_pinned` and the region of `demand()`.

### Fixed

- **`flui-view`**: a kept-alive child whose last hold is released leaves in the next frame. It
  stayed attached until the next scroll.

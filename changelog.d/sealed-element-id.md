### Added

- **`flui-foundation`**: `SlotSet::shrink` to release spare capacity and return sparse sets (at most
  32 keys) to linear scan mode under memory pressure, wired into `BuildOwner::reclaim` and
  `PipelineOwner::reclaim`.
- **`flui-view`**: `ElementTree::try_new`, `ElementTree::named`, and
  `WidgetsBinding::with_focus_manager_and_tree` for fallible seal leasing and `SlotName` lookup
  ([ADR-0635](/docs/adr/ADR-0635-an-element-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md)).

### Changed

- **`flui-foundation` / `flui-view`**: `ElementId` is now a sealed key (`GenId<markers::Element>`
  over `SealedKey`, matching `RenderId`), rejecting foreign and fixture ids across `ElementTree`
  and `BuildOwner` in O(1); exhausted slots retire instead of panicking on removal
  ([ADR-0635](/docs/adr/ADR-0635-an-element-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md)).
- **`flui-foundation`**: `inspect::Link::Element` and `inspect::Links::element` now carry
  `SlotName` instead of `ElementId`, matching `Link::Render`.

### Removed

- **`flui-foundation`**: `ElementId::new_gen`, `ElementId::as_u64`, `ElementId::generation`, and
  `ElementId`'s `Serialize`/`Deserialize` implementations (use `ElementId::name()` / `SlotName`
  outside the owning tree, and `ElementId::fixture` in tests).

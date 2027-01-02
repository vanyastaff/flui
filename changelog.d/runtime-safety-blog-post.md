### Added

- **`flui-rendering`**: added bounded child index `Fin<N>`, `NonLeafArity`, `PaintContext` child-painting methods on `Optional`, `Exact<N>`, `AtLeast<N>` and `Range<MIN, MAX>`, and `LayoutContext` `Fin<N>` methods on `Exact<N>`.
- **`flui-foundation`**: added `SealedGenSlots::holds` for niche-packed `Option<Count>` slot headers, `const fn QuarterTurns::from_int`, and Kani byte-preservation and sealed-key proofs.

### Fixed

- **`flui-rendering`**: statically gated child layout and placement methods off `LayoutContext` for `Leaf` and `Never` render objects, made `Never` an uninhabited empty `enum`, and enforced `MIN <= MAX` at compile time on `Range<MIN, MAX>`.
- **`flui-protocol`**: rejected unknown JSON fields (`deny_unknown_fields`, protocol `0.111`) on client locators, state filters, text matchers, queries and action parameters so typos cannot degrade filters into wildcards, while keeping server replies forward-compatible.
- **`flui-layer`**: replaced per-frame `FxHashMap` clearing in `LayerDiffer` with dense `SlotIndex<RenderId>` lookup and post-burst capacity reclamation.
- **`flui-painting`**: cached parsed `skrifa::FontRef` across runs of one face in `ShapedParagraph::letters` and skipped unreadable fallback runs instead of returning `None` for the whole paragraph.
- **`flui-hot-reload`**: preserved mapped base-pointer provenance and added `sizeofcmds` and `SizeOfHeaders` bounds checks when reading Mach-O and PE executable ranges.
- **`flui-foundation`**: stopped `CountingAllocator` from counting failed (`null`) allocations, gated `GenSlots::seed_generation` behind `testing`, removed `Option` discriminant padding from `ValueNotifier<T>`, and aligned `heap::Counted`'s counter to 128 bytes.


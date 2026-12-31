# ADR-0633: A package keeps its caches in the UI runtime, and the maps of one share their tiles

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Related:** [ADR-0387](ADR-0387-each-ui-runtime-keeps-one-image-cache.md) (the image cache of a runtime),
  [ADR-0152](ADR-0152-capability-seam-revised.md) (capabilities, what a provider keeps for one runtime),
  [ADR-0237](ADR-0237-window-state-and-host-notices.md) decision 9 (memory pressure),
  [ADR-0613](ADR-0613-a-map-is-drawn-by-flui-over-the-gestures-of-the-viewer-and-its-tiles-are-painted-near-the-camera.md) (the map)

## Context and problem statement

Each `MapView` had tiles of its own. An overview beside a map loaded the same tiles twice and asked the server for up to
six at once each, where the policy of a public server counts the client and not the view. A page that was left and opened
again began empty. As the system ran short of memory a map kept what it did not show, up to 48 MiB on a phone and 192 MiB
elsewhere.

A UI runtime trims caches under memory pressure (`RuntimeLocals`), but only the provider of a capability reached them, and
`flui-map` is a package over `flui-sdk` that registers no provider.

## Decision drivers

- An application writes `MapView::new(&map, source)` twice and nothing else.
- What a package keeps ends with the runtime and is given back under memory pressure without a registration.
- No `static` and no thread-local: two runtimes on one thread, as in a test, share nothing.

## Considered options

1. A capability every host registers that hands out the runtime's own caches, one for each type a package names.
2. A value `MapTiles` that the application makes and gives to each view.
3. A scope in the tree over the views that share.
4. A plugin of `flui-map` that the application registers.

## Decision

Option 1.

**The caches.** `RuntimeCachesCapability` hands out `RuntimeCaches`. `get::<T>()` answers with the runtime's one `T`, made with
`T::default()` at first, where `T: ReclaimMemory`. The type is the key, so a package that names a private one shares it with
nobody. The built-in tier registers it on every host, the headless one included.

**The maps.** Views whose sources have the same tiles, cut for the same picks of a style, have one loader: the requests under
way, six at most, the tiles, and what is known to lack. Two styles that differ in colours or widths share. Each view says what
it wishes for, in its order, and the loader takes the first wish of each in turn, then the second. A request goes on while any
view wishes for its tile. What a view shows or wishes for stays; others stay while all take no more than the views have room for
together, and 48 MiB on a phone and in a browser or 192 MiB elsewhere at most.

**A view that goes** takes its room along. The tiles of a source that nobody shows stay in what the bound leaves free beside those that
are shown, the sources left last first, so a page that comes back has its map in its first frame.

**Memory pressure.** On either level all goes but what a view shows or wishes for. It comes back from the disk where the server
lets it be kept (ADR-0612).

### Consequences

- Good, because a second view of the same place costs no request and no memory for tiles.
- Good, because another package has the same way to a cache of its runtime.
- Neutral, because the tiles of a map nobody shows take memory, within the same bound, until another needs it or the system asks.
- Bad, because views in two runtimes of one application load each for itself.

### Confirmation

- `crates/flui-map/tests/sharing.rs`: a tile that two views show is asked for once, a request outlives the view that made it, a page that
  comes back has its map at once, a notice of the system sends away what is not shown and nothing that is. The unit tests of `loader.rs` hold the
  turns, the room and what is left of a source nobody shows.

## Pros and cons of the options

### 1. The caches of the runtime

- Good, because the ledger and the notice exist and nothing is added beside them.
- Bad, because `T::default()` takes no settings: a cache with some takes them at its first use.

### 2. A value the application makes

- Good, because who shares with whom is written down.
- Bad, because an application that does not know of it loads twice, and has to tell it of memory pressure.

### 3. A scope in the tree

- Good, because it ends with its part of the tree.
- Bad, because it is forgotten as easily, and views in two windows have no common ancestor.

### 4. A plugin

- Good, because it needs no new capability.
- Bad, because a map without it would work and load twice, which nobody would notice.

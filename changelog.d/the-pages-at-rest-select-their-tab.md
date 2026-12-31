### Added

- **`ScrollPosition::is_held`**: whether a finger that stopped a scroll view holds it still. A position that neither
  scrolls nor is held is at rest. A `ScrollOffsetWriter` states it with `hold` and `release_hold`.

### Fixed

- **`TabBarView`**: a page turned by a key, by an assistive scroll or by the focus going into it selects its tab. The
  selected tab stayed behind.
- **`TabBarView`**: a finger that catches the pages on their way holds them, and nothing is selected before it lifts. The
  pages went on under the finger.
- **`TabBar`**: a tap on the selected tab brings back the pages a finger sent to another. It did nothing.

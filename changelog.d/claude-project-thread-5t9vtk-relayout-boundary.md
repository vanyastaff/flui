### Fixed

- A child whose layout recovers below a relayout boundary has the nodes above it that laid out against its stand-in laid out again in the same frame, so an overflow clip, a first-that-fits choice or a wrap's split above it is decided from the recovered child instead of lasting until an unrelated layout. A degraded node whose children are removed is healthy again once it lays out as a leaf.

### Fixed

- Layout-poisoned nodes now count a degradation when answering intrinsic queries in `box_intrinsic_query_borrowed_impl`, and ancestors no longer cache intrinsic answers computed over a degraded descendant, preventing `RenderSliverResizingHeader` from collapsing to its minimum after a poisoned descendant recovers on resize.

### Fixed

- A `go` on a Router whose page panics in a `PopScope` callback as it leaves, or that ends a `RouteResult` whose waker panics, no longer strands pages of the old stack on the screen: the next push, `go` or pop takes them off. A system Back takes the stranded page off and no other; on the stranded shell of a nested route it first goes back inside the shell's `Outlet`.
- A push or a pop made in the `PopScope` callback of a page a `go` takes off is kept: the `go` no longer pops the pages it left or placed.

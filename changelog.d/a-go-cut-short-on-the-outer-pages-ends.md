### Fixed

- A `go` on a Router whose page panics in a `PopScope` callback as it leaves, or that ends a `RouteResult` whose waker panics, no longer strands pages of the old stack on the screen: the next push, `go` or pop takes them off, and a system Back takes the stranded page off and no other.
- A push or a pop made in the `PopScope` callback of a page a `go` takes off is kept: the `go` no longer pops the pages it left or placed.

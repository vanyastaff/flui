### Fixed

- A `go` or a replacement on a Router whose page panics in a `PopScope` callback as it leaves no longer strands pages of the old stack on the screen: the next push, pop or Back takes them off.

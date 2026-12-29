### Fixed
- A `RouterHandle::go` that takes a whole nested run off tells the `PopScope`s of the pages on its `Outlet`, from the top one down, and not those of its shell alone (#3453).

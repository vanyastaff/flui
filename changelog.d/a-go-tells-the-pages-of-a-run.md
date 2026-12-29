### Fixed
- A `RouterHandle::go` that takes a whole nested run off tells the `PopScope`s of every page of the run, from the top one down, and not those of its shell alone (#3453).

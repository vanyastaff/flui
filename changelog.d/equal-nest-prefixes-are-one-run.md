### Changed

- Two locations open one shell of a nested router when the parameters of their `#[nest]` prefix are
  equal by `==`, as `RouterHandle::go` already compares pages. The printed prefixes were compared,
  so a parameter whose `==` takes two spellings for equal (a name compared without its case) could
  leave a stack whose saved tabs `Restore::park` refused.

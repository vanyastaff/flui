### Changed

- **`flui-protocol`** (breaking): `error::ErrorObject` is one pointer wide and points to its fields,
  `error::ErrorFields`, which are read and written through it as before and taken out by
  `ErrorObject::into_fields`. No signature boxes it any more: `Request::check_run`, `ServerLine::Failed` and
  `CallError::Failed` hold it as it is, and `CallError::failed` is gone. The wire does not change.
- **`flui-driver`**, **`flui-testing`** (breaking): the methods of `mcp::Host`, `Arguments::for_run`,
  `TestError::Agent` and the errors of a scenario hold an `ErrorObject` in place of a `Box` of one.

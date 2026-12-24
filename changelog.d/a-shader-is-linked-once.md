### Changed

- **`flui-engine`**: an application carries each shader file once, where every shader carried its own
  copy of the files it shares. The counter of `flui create` is 0.79 MB smaller, 24.0 MB on Linux and
  15.4 MB on the web before compression.

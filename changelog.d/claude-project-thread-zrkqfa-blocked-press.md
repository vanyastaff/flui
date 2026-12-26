### Fixed

- **`flui-interaction`**: a long press, a double tap and a tap of several contacts are announced when
  they win their contacts. Beside a `RequireFailure` branch that was still undecided they were
  announced as soon as they were complete, so the preferred gesture and the fallback could both be
  heard. A press released while it waits is announced from start to end when the win comes, and
  cancelled when the preferred gesture wins.

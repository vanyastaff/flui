### Added

- **`examples/gallery`**: the widget gallery, `cargo run -p flui-gallery`. Each widget of
  `flui::widgets`, `flui::material` and `flui::cupertino` gets a page of its stories, one per
  state or variant; the first ten pages are in, and `examples/gallery/coverage.toml` lists the
  widgets still without one. A catalog name with no page and no classification fails the
  gallery's tests ([ADR-0409](/docs/adr/ADR-0409-every-catalog-widget-has-a-gallery-page-held-by-the-gallerys-own-test.md)).

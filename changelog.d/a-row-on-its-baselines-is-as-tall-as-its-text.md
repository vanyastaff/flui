### Fixed

- **`flui-objects`**: a `Row` aligned on its baselines answers the height it lays out in, from the highest ascent to the lowest descent. An `IntrinsicHeight` over one used to take the tallest child alone, and text of two sizes hung out of it.

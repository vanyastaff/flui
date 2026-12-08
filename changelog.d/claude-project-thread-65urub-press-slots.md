### Added

- Material's `InkWell` takes `on_double_tap`, `on_long_press` and `on_secondary_tap`, as Flutter's does. A well with any press handler is enabled; it takes a primary press only while its tap, double tap or long press has a handler, and offers assistive technology a click only for `on_tap`. With a double-tap handler a lone tap fires after the double-tap timeout.

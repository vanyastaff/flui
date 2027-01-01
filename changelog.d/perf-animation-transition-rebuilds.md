### Changed

- `flui-widgets`: replace per-frame `AnimatedBuilder` + static `Opacity` in `AnimatedCrossFade` with `FadeTransition` (`RenderAnimatedOpacity`) so cross-fading does not rebuild child widget wrappers on every tick.
- `flui-material`: drive `SharedAxisTransition` with `ScaleTransition` and `MatrixTransition` instead of per-frame `Transform` rebuilds, and mirror horizontal slide direction under `TextDirection::Rtl` for `SharedAxis::Horizontal` and `FadeForwards`.

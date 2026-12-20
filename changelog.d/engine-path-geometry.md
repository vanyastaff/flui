### Added

- `RasterCounters::dashed_strokes_drawn_solid` in `flui-foundation`: the dashed strokes drawn solid because their pattern is not valid, cut more than 4096 dashes or walked more than 16384 intervals, in frame telemetry, `FrameReport` and the devtools timeline. Such a stroke is also traced, where before it drew solid in silence.

### Changed

- A dash of a curved stroke in `flui-engine` is the curve itself, split at the dash's ends and stroked at the stroke's tolerance, where before it was a chord of a flattening at half a device pixel that left the dash off the solid stroke. All the dashes of a stroke are one lyon call, and each contour starts the pattern again, as Skia and the HTML canvas do.
- `DashPattern::is_valid` in `flui-painting` takes SVG's rule: at least one interval, every interval finite and not negative, with a positive finite cycle length (doubled when the interval count is odd). A zero-length dash draws a dot under a round or square cap, turned to the path, and nothing under a butt one; a negative, empty, zero-sum or overflowing pattern draws the stroke solid (while `Canvas` continues to refuse non-finite patterns at record under `RefusedOps::geometry`).
- A dashed stroke is cached in the path cache under its pattern. The cache's scale bucket is a sixteenth of an octave of the scale, where before scales 0.005 and 0.0149 shared one, and a hairline is keyed by the width it is stroked at.
- `Canvas::draw_atlas`'s blend mode combines each colour with its sprite, the sprite as the source and the colour as the destination, and the paint's blend mode composites the result; before, the atlas's mode composited and every colour tinted. A particle emitter's colours tint its sprites under `Modulate`.

### Fixed

- A path with a coordinate past the `f32` range is refused at record with `GeometryError::Unrepresentable`, and one with more commands than the frame's element budget has left with a `Limit`, both before lyon reads it.

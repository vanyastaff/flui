### Fixed

- The analytic shadow and `MaskFilter` blur of a rectangle, rounded rectangle, oval and rounded superellipse in `flui-engine` are the shape's convolution with the Gaussian instead of a straight edge's profile at the distance to the shape: a sharp corner is a quarter where it was a half, a box near sigma in size is no longer lit as though it were wide, and an inset shadow's hole lights the same way (ADR-0479).

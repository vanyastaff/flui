### Changed

- **`flui-engine`**: a solid stroke of a rounded rectangle whose corners are elliptical, and a
  solid `draw_drrect` whose inner shape nests in the outer one but is not its concentric band
  (elliptical radii, sides inset by different widths, inner corners of their own), draw as one
  analytic instance instead of a Lyon tessellation. The stroke covers every point within half its
  width of the contour, and the ring is the outer shape less the inner one. A rounded box's
  elliptical corner now measures the Euclidean distance to its arc, which also moves the
  anti-aliased edge of elliptical fills, gradient fills and clips at the sharp end of a long
  ellipse onto the curve. A solid stroke of a rounded rectangle with a coordinate that is not
  finite draws nothing and leaves the frame's later draws recorded.

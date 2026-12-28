### Fixed

- **A child painted twice was walked twice** (flui-rendering): a parent that paints a child at two
  places of its content reported the child's input regions and presented nodes twice, and
  `PipelineOwner::painted_before` read the first of the two paints. Each child now counts once, at its
  last paint, with the opacity it has there.

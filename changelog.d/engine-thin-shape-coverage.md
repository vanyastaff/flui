### Fixed

- A rectangle, rounded rectangle, line, circle or oval thinner than one device pixel, and a stroke band of a rounded rectangle thinner than one, cover their area in `flui-engine` under any affine transform instead of tending to half coverage: a 0.3 pixel rectangle sums to its area within 1/16 where it drew 143% too much, and a 0.25 pixel circle where it drew 284% too much. Solid, gradient, image and fragment-program fills share the rule. A stroke of a rounded rectangle under one device pixel across takes the tessellated route.

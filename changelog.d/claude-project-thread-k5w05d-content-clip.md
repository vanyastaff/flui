### Fixed

- A partial frame skipped a node whose own content holds an anti-aliased clip that cuts the node's ink away entirely, although the clip's fractional edge shows that ink in a pixel the two share; moving such a clip did not damage that pixel either. The node's bound now keeps the strip of the clip nearest to the content.

### Changed

- A rounded rectangle or superellipse clip whose interior holds every pixel its draws can write no longer resolves a coverage mask for them: the draws go out unclipped, with the same pixels, and save the mask's render pass and texture.

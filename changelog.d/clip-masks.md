### Changed

- A rounded rectangle or superellipse clip whose interior holds every pixel its draws can write no longer resolves a coverage mask for them: the draws go out unclipped, with the same pixels, and save the mask's render pass and texture.
- A clip mask answers without sampling every pixel whose samples all lie inside the clip, not only the pixels whose whole square does: a pixel-aligned edge no longer costs a band of sampled pixels, and a clip whose edge is the draws' scissor resolves no mask.

// The sheet of a page of path pieces in a draw that binds its viewport, clip and paint below it;
// a pass with fewer groups declares `path_sheet` itself (`effects/path_shadow_tiles.wgsl`).
@group(3) @binding(0)
var path_sheet: texture_2d<f32>;


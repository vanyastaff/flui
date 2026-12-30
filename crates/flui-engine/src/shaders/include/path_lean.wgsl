// How the tile space of a path leans against the path's own (`DrawnLean`): `lean` up to one is the
// share of `y` its `x` takes, and what is past `PATH_LEANS_DOWN` the share of `x` its `y` takes.

const PATH_LEANS_DOWN: f32 = 4.0;

fn pathLeanShares(lean: f32) -> vec2<f32> {
    return select(vec2<f32>(0.0, lean - PATH_LEANS_DOWN), vec2<f32>(lean, 0.0), abs(lean) <= 1.0);
}

// Where a point of tile space lies in it before it leans.
fn pathUnleaned(at: vec2<f32>, lean: f32) -> vec2<f32> {
    return at - pathLeanShares(lean) * at.yx;
}

// The linear part `[m00, m10, m01, m11]` that takes tile space to the device, for the one that
// takes it there before it leans.
fn pathLeaned(linear: vec4<f32>, lean: f32) -> vec4<f32> {
    let shares = pathLeanShares(lean);
    return vec4<f32>(
        linear.xy - shares.y * linear.zw,
        linear.zw - shares.x * linear.xy,
    );
}

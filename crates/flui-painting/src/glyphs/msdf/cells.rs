//! What a field draws between its texels.
//!
//! The channels of two neighbouring texels may measure to different edges.
//! Mixed, their median can then turn to the other side of the outline far from
//! it, which draws a speck. A texel's fourth byte, the plain distance, tells
//! where that happens.

/// How far from the outline, in texels, the wrong side is a speck. Nearer, a
/// sharp corner is where the plain distance is the one that is wrong.
const SPECK: f32 = 0.45;

/// Points looked at along each side of a cell.
const STEPS: u8 = 8;

/// Gives the corners of every cell that draws a speck the plain distance in
/// all channels. `texels` lie in rows of `width`; `inv_range` is one over the
/// distance, in texels, between the encoded 0 and 1.
pub(super) fn take_specks_out(texels: &mut [[u8; 4]], width: usize, inv_range: f32) {
    let speck = SPECK * inv_range * 255.0;
    // The row above and the row at hand.
    let (mut above, mut here) = (Vec::with_capacity(width), Vec::with_capacity(width));
    for start in (0..texels.len()).step_by(width) {
        std::mem::swap(&mut above, &mut here);
        here.clear();
        here.extend(texels[start..][..width].iter().map(channels_astray));
        for (col, (above, here)) in above.windows(2).zip(here.windows(2)).enumerate() {
            let astray: u8 = above[0] | above[1] | here[0] | here[1];
            // Two channels on the right side at each corner hold the median.
            if astray.count_ones() < 2 {
                continue;
            }
            let at = start + col;
            let cell = [at - width, at - width + 1, at, at + 1];
            if draws_a_speck(cell.map(|at| texels[at]), speck) {
                for at in cell {
                    texels[at] = [texels[at][3]; 4];
                }
            }
        }
    }
}

/// The channels that lie on the other side of the outline than the texel, a
/// bit each.
fn channels_astray(texel: &[u8; 4]) -> u8 {
    let [r, g, b, plain] = texel.map(|byte| byte >> 7);
    (r ^ plain) | (g ^ plain) << 1 | (b ^ plain) << 2
}

/// Whether the cell between four texels, its upper two first, shows the wrong
/// side of the outline farther than `speck` from it.
fn draws_a_speck(corners: [[u8; 4]; 4], speck: f32) -> bool {
    let along = |step: u8| (f32::from(step) + 0.5) / f32::from(STEPS);
    (0..STEPS * STEPS).any(|step| {
        let (x, y) = (along(step % STEPS), along(step / STEPS));
        let [red, green, blue, plain] = std::array::from_fn(|channel| {
            let [nw, ne, sw, se] = corners.map(|texel| f32::from(texel[channel]) - 127.5);
            let (north, south) = (nw + (ne - nw) * x, sw + (se - sw) * x);
            north + (south - north) * y
        });
        let median = red.min(green).max(red.max(green).min(blue));
        plain.abs() > speck && (median > 0.0) != (plain > 0.0)
    })
}

//! A mask draws under any map its subtree is drawn under.
use super::*;

/// A red square under a mask that keeps all of it, scaled about the middle of the frame and turned.
///
/// Red-check: take the way back through a 4x4 inverse again in `end_shader_mask`, and at some of
/// these scales its last bit is off, the map is refused and the whole frame is.
/// ```diff
/// src/painter/shader_mask.rs
/// -            let Some(inverse) = affine.inverted() else {
/// +            let Some(inverse) = Some(ValidatedAffine::try_new(matrix.inverse())?) else {
/// ```
pub(super) fn a_mask_draws_under_every_scale_and_turn(renderer: &HeadlessRenderer) {
    let half = f64::from(SIDE) / 2.0;
    for step in 0..40_u32 {
        let scale = 0.5 + f64::from(step) * 0.1;
        for turn in [0.0, 0.35] {
            let map = Matrix4::translation(half, half, 0.0)
                * Matrix4::rotation_z(turn)
                * Matrix4::scaling(scale, scale, 1.0)
                * Matrix4::translation(-half, -half, 0.0);
            let area = Rect::from_xywh(half - 8.0, half - 8.0, 16.0, 16.0);
            let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(map)));
            let masked = tree.push_child(
                tree.root(),
                Layer::from(ShaderMaskLayer::new(
                    Shader::solid(Color::WHITE),
                    BlendMode::DstIn,
                    area,
                )),
            );
            tree.push_child(masked, picture(area, Color::RED));
            let shown = renderer
                .render_layer_tree(&tree, (SIDE, SIDE))
                .unwrap_or_else(|error| panic!("scale {scale}, turn {turn}: {error}"));
            expect_pixel(&shown, (SIDE / 2, SIDE / 2), [255, 0, 0, 255]);
        }
    }
}

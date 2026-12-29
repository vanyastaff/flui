//! What the alpha of a material's base colour means (ADR-0583).

/// How the alpha of a [`PbrMaterial`](super::PbrMaterial)'s base colour, its texture's times that
/// of [`base_color`](super::PbrMaterial::base_color), is read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum AlphaMode {
    /// A painted surface: where its texture is not opaque it blends over what was drawn before it,
    /// and a base colour whose own alpha is below one makes the whole of it translucent.
    #[default]
    Painted,
    /// Alpha is ignored: the surface covers what is behind it everywhere.
    Opaque,
    /// The surface is there where its alpha is at least `cutoff`, and nowhere else: a leaf, a
    /// grille. It casts a shadow of its shape, and the order of such surfaces changes nothing.
    ///
    /// A ray still meets the whole mesh, holes included.
    Cutout {
        /// From `0.0`, everything, to `1.0`, only what is wholly opaque.
        cutoff: f32,
    },
    /// The whole surface is translucent, as [`PbrMaterial::is_translucent`](super::PbrMaterial::is_translucent)
    /// says.
    Blend,
}

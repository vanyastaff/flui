//! [`Lerp`] implementations for the painting value types.
//!
//! Orphan-rule legal: `Lerp` is defined in `flui_foundation::geometry`, and `Color`/`Alignment`/`BoxDecoration` are local to this crate. These let one
//! generic `Tween<V: Lerp>` in flui-animation interpolate them without a
//! bespoke per-type tween struct.
//!
//! `HslColor` and `HsvColor` implement it in `styling/hsl_hsv.rs`, beside the
//! hue rule their two implementations share.
//!
//! `BorderRadius` is **not** here: it is `flui_foundation::geometry::Corners<Radius>`,
//! a `flui_foundation::geometry` type, so its `Lerp` lives there — the `Lerp for Corners<T>`
//! blanket also makes `Tween<BorderRadius>` work without another tween type.

use flui_foundation::geometry::Lerp;

use crate::Alignment;
use crate::styling::{BoxDecoration, Color, MeshGradient};
use crate::typography::BaselineShift;

impl Lerp for Color {
    #[inline]
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        // The `Lerp` contract is no-clamp: `t` may fall outside [0, 1] so
        // overshoot curves (elastic/back) propagate through `Tween<Color>`.
        // `Color::lerp` clamps `t`, which would flatten that overshoot, so this
        // takes the same premultiplied Oklab interpolation without the clamp.
        Color::lerp_unclamped(*self, *other, t)
    }
}

impl Lerp for Alignment {
    #[inline]
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        Alignment::lerp(*self, *other, t)
    }
}

/// [`BoxDecoration::lerp`], so `Tween<BoxDecoration>` drives a
/// decoration animation without a decoration-specific tween type.
///
/// The decoration is the property that owns its domain (see the trait's
/// "Domains belong to the property"): a paired gradient's geometry
/// extrapolates with `t`, while colors, border widths, radii and shadows
/// saturate at the endpoints, because an overshooting blur or border width
/// would leave the range a painter accepts.
impl Lerp for BoxDecoration {
    #[inline]
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        BoxDecoration::lerp(self, other, t)
    }
}

/// [`MeshGradient::lerp`]; between grids of different sizes, the first half way and the second from
/// there.
impl Lerp for MeshGradient {
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        let switched = || if t < 0.5 { self } else { other };
        Self::lerp(self, other, t).unwrap_or_else(|| switched().clone())
    }
}

/// Interpolates what has a magnitude and switches the rest half way.
///
/// A size, spacing, line height, shift by hand or colour set on both ends interpolates; a
/// weight interpolates through its CSS number to the nearest weight; shadow
/// lists of equal length interpolate pairwise. Anything set on one end only,
/// and every discrete field (family, style, features, variations, sizing),
/// takes the start before `t = 0.5` and the end from there. Font size and
/// line height never go below zero, and a font size stays positive, even
/// where `t` overshoots; the line a size and a relative height resolve to is
/// no taller than the taller end's, and spacing stays finite in `f32`.
impl Lerp for crate::typography::TextStyle {
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        fn both<V>(a: Option<V>, b: Option<V>, t: f64, mix: impl Fn(V, V) -> V) -> Option<V> {
            match (a, b) {
                (Some(a), Some(b)) => Some(mix(a, b)),
                (a, _) if t < 0.5 => a,
                (_, b) => b,
            }
        }
        // Overflow-aware: finite magnitudes keep a finite interpolation.
        let scalar = |a: f64, b: f64| a.lerp_to(&b, t);
        let near = if t < 0.5 { self } else { other };
        let shadows = match (self.shadows(), other.shadows()) {
            (Some(from), Some(to)) if from.len() == to.len() => Some(
                from.iter()
                    .zip(to.iter())
                    .map(|(a, b)| crate::styling::Shadow {
                        color: a.color.lerp_to(&b.color, t),
                        offset: flui_foundation::geometry::Offset::new(
                            scalar(a.offset.dx, b.offset.dx),
                            scalar(a.offset.dy, b.offset.dy),
                        ),
                        blur_radius: scalar(a.blur_radius, b.blur_radius).max(0.0),
                    })
                    .collect::<std::sync::Arc<[crate::styling::Shadow]>>(),
            ),
            _ => near.shadows().cloned(),
        };
        let font_size = both(
            self.font_size(),
            other.font_size(),
            t,
            // Shaping needs a strictly positive size it can represent: an
            // overshoot stops inside the positive finite f32 range.
            |a, b| scalar(a, b).clamp(f64::from(f32::MIN_POSITIVE), f64::from(f32::MAX)),
        );
        let height = both(self.height(), other.height(), t, |a, b| {
            scalar(a, b).max(0.0)
        });
        let height = match (font_size, height) {
            (Some(size), Some(height)) => Some(bounded_height(size, height, [self, other])),
            // Both ends resolve against the same inherited size, so the
            // taller relative height bounds the blend.
            (None, Some(height)) => {
                let tallest = self
                    .height()
                    .unwrap_or(0.0)
                    .max(other.height().unwrap_or(0.0));
                Some(height.min(tallest))
            }
            (_, None) => None,
        };
        // Shaping narrows spacing to f32: an overshoot stops inside its
        // finite range.
        let spacing =
            |a: f64, b: f64| scalar(a, b).clamp(-f64::from(f32::MAX), f64::from(f32::MAX));
        near.clone()
            .with_fill(both(
                self.fill().cloned(),
                other.fill().cloned(),
                t,
                |a, b| a.lerp_to(&b, t),
            ))
            .with_background_color(both(
                self.background_color(),
                other.background_color(),
                t,
                |a, b| a.lerp_to(&b, t),
            ))
            .with_font_size(font_size)
            .with_letter_spacing(both(
                self.letter_spacing(),
                other.letter_spacing(),
                t,
                spacing,
            ))
            .with_word_spacing(both(self.word_spacing(), other.word_spacing(), t, spacing))
            .with_height(height)
            .with_baseline_shift(match (self.baseline_shift(), other.baseline_shift()) {
                (Some(BaselineShift::Em(from)), Some(BaselineShift::Em(to))) => {
                    Some(BaselineShift::Em(spacing(from, to)))
                }
                _ => near.baseline_shift(),
            })
            .with_font_weight(both(self.font_weight(), other.font_weight(), t, |a, b| {
                let mixed = scalar(f64::from(a.value()), f64::from(b.value()));
                crate::typography::FontWeight::saturating(mixed).unwrap_or(if t < 0.5 {
                    a
                } else {
                    b
                })
            }))
            .with_shadows(shadows)
            .with_decoration(lerp_decoration(self.decoration(), other.decoration(), t))
    }
}

/// Two decorations of the same lines and shape blend their colour and
/// thickness; any other pair switches at the midpoint.
fn lerp_decoration(
    from: Option<crate::typography::TextDecoration>,
    to: Option<crate::typography::TextDecoration>,
    t: f64,
) -> Option<crate::typography::TextDecoration> {
    use crate::typography::DecorationThickness;
    match (from, to) {
        (Some(a), Some(b)) if a.lines == b.lines && a.style == b.style => {
            let near = if t < 0.5 { a } else { b };
            let color = match (a.color, b.color) {
                (Some(from), Some(to)) => Some(from.lerp_to(&to, t)),
                _ => near.color,
            };
            // An overshooting curve stops inside the thickness's range.
            let scale = f64::from(a.thickness.get())
                .lerp_to(&f64::from(b.thickness.get()), t)
                .clamp(
                    f64::from(f32::MIN_POSITIVE),
                    f64::from(DecorationThickness::MAX.get()),
                );
            Some(crate::typography::TextDecoration {
                color,
                thickness: DecorationThickness::try_new(scale).unwrap_or(near.thickness),
                ..near
            })
        }
        _ if t < 0.5 => from,
        _ => to,
    }
}

/// `height`, lowered where needed so the line it resolves to (`height ×
/// size`) is no taller than the taller end's. Two shapeable ends can trade a
/// huge size against a huge relative height, and their blend multiplies two
/// halves of each. When an end sets no size or height of its own, the bound
/// is what shaping can represent: a line height finite in `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "shaping resolves the line height in f32"
)]
fn bounded_height(size: f64, height: f64, ends: [&crate::typography::TextStyle; 2]) -> f64 {
    let representable = f64::from(f32::MAX);
    let tallest = ends
        .iter()
        .map(|end| {
            end.font_size()
                .zip(end.height())
                .map(|(size, height)| size * height)
        })
        .try_fold(0.0_f64, |tallest, line| line.map(|line| tallest.max(line)))
        .map_or(representable, |tallest| tallest.min(representable));
    if size * height <= tallest {
        return height;
    }
    let bounded = tallest / size;
    if (bounded as f32 * size as f32).is_finite() {
        bounded
    } else {
        // The quotient can round up past the bound; one step down cannot.
        f64::from((bounded as f32).next_down())
    }
}

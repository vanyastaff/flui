//! Text off the baseline of its line (ADR-0580): how large it is drawn and how far it is raised.

use std::ops::Range;

use parley::FontContext;
use parley::fontique::{Attributes, FamilyId, QueryFamily};
use parley::style::{LineHeight, StyleProperty, VerticalAlign};
use skrifa::raw::TableProvider;
use smallvec::SmallVec;

use super::Unpainted;
use super::family::{families_of, generic_of};
use crate::text_layout::font_resolve::Family;
use crate::typography::{BaselineShift, TextStyle};

/// How a script of a font stands, in shares of the font size.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Script {
    size: f32,
    up: f32,
}

/// Where a span stands that is not on its line's baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shifted {
    /// The size it is drawn at.
    size: f32,
    /// How far its baseline is above the line's.
    up: f32,
}

/// Where text styled `style` in a paragraph styled `default` stands; `None` on the baseline.
pub(super) fn shift_of(
    style: Option<&TextStyle>,
    default: Option<&TextStyle>,
) -> Option<BaselineShift> {
    let set = |style: Option<&TextStyle>| style.and_then(TextStyle::baseline_shift);
    let shift = set(style).or_else(|| set(default))?;
    (shift != BaselineShift::Em(0.0)).then_some(shift)
}

impl Shifted {
    /// Where a span `size` large, styled `style` in a paragraph styled `default`, stands; `None`
    /// for one on the baseline.
    pub(super) fn of(
        fonts: &mut FontContext,
        style: Option<&TextStyle>,
        default: Option<&TextStyle>,
        size: f32,
    ) -> Option<Self> {
        let shift = shift_of(style, default)?;
        let names_a_font = |style: &&TextStyle| {
            style.font_family().is_some() || !style.font_family_fallback().is_empty()
        };
        let style = style.filter(names_a_font).or(default);
        let script = match shift {
            BaselineShift::Superscript => Script::superscript(fonts, style),
            BaselineShift::Subscript => Script::subscript(fonts, style),
            #[expect(
                clippy::cast_possible_truncation,
                reason = "`validate_request` checked it in Parley's f32 layout space"
            )]
            BaselineShift::Em(up) => Script {
                size: 1.0,
                up: up as f32,
            },
        };
        Some(Self {
            size: size * script.size,
            up: size * script.up,
        })
    }

    /// What sets the text of `range` so. Its box is of no height, so a script is inside the one its
    /// line has without it.
    pub(super) fn properties(self) -> [StyleProperty<'static, Unpainted>; 3] {
        [
            StyleProperty::FontSize(self.size),
            StyleProperty::LineHeight(LineHeight::Absolute(0.0)),
            StyleProperty::VerticalAlign(VerticalAlign::length(self.up)),
        ]
    }
}

impl Script {
    /// Drawn where a font says nothing that can be used: the shifts are those of `super` and `sub` in
    /// Chromium, the size that of Firefox in large text.
    const SUPERSCRIPT: Self = Self {
        size: 2.0 / 3.0,
        up: 1.0 / 3.0,
    };
    const SUBSCRIPT: Self = Self {
        size: 2.0 / 3.0,
        up: -1.0 / 5.0,
    };

    fn superscript(fonts: &mut FontContext, style: Option<&TextStyle>) -> Self {
        Self::in_font(fonts, style, |os2| {
            (
                os2.y_superscript_y_size(),
                f32::from(os2.y_superscript_y_offset()),
            )
        })
        .unwrap_or(Self::SUPERSCRIPT)
    }

    fn subscript(fonts: &mut FontContext, style: Option<&TextStyle>) -> Self {
        let below = |os2: &skrifa::raw::tables::os2::Os2<'_>| {
            (
                os2.y_subscript_y_size(),
                f32::from(os2.y_subscript_y_offset()),
            )
        };
        /// How far down one goes: lower, its line grows for it.
        const LOWEST: f32 = 0.4;
        let below = Self::in_font(fonts, style, below).filter(|script| script.up <= LOWEST);
        below.map_or(Self::SUBSCRIPT, |script| Self {
            up: -script.up,
            ..script
        })
    }

    /// The script the first face of `style` gives in units of its design, raised by the offset it
    /// says; `None` for one that no reader takes for a script. Many fonts leave these fields at
    /// zero, or at another font's.
    fn in_font(
        fonts: &mut FontContext,
        style: Option<&TextStyle>,
        read: impl FnOnce(&skrifa::raw::tables::os2::Os2<'_>) -> (i16, f32),
    ) -> Option<Self> {
        /// Smaller is not legible, and larger is not a script.
        const SIZES: Range<f32> = 0.4..0.9;
        const SHIFTS: Range<f32> = 0.05..0.6;
        let collection = &mut fonts.collection;
        let named: SmallVec<[Family<'_>; 4]> = families_of(collection, style).collect();
        let mut families: SmallVec<[FamilyId; 4]> = SmallVec::new();
        for family in named {
            match family {
                Family::Name(name) => families.extend(collection.family_id(name)),
                generic => families.extend(collection.generic_families(generic_of(&generic))),
            }
        }
        let mut query = collection.query(&mut fonts.source_cache);
        query.set_families(families.into_iter().map(QueryFamily::Id));
        query.set_attributes(Attributes::default());
        let face = query.first_available_font()?;
        let font = skrifa::FontRef::from_index(face.blob.as_ref(), face.index).ok()?;
        let em = f32::from(font.head().ok()?.units_per_em());
        let (size, offset) = read(&font.os2().ok()?);
        let script = Self {
            size: f32::from(size) / em,
            up: offset / em,
        };
        let stands = SIZES.contains(&script.size) && SHIFTS.contains(&script.up);
        stands.then_some(script)
    }
}

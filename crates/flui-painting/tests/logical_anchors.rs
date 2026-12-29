//! Gradients and decoration images whose anchors follow the text direction (ADR-0579 §2).

use flui_foundation::TextDirection::{Ltr, Rtl};
use flui_painting::paint::{Image, TileMode};
use flui_painting::styling::{
    BoxDecoration, Color, DecorationImage, Gradient, LinearGradient, RadialGradient, SweepGradient,
};
use flui_painting::{Alignment, AlignmentDirectional, AlignmentGeometry};

const RAMP: [Color; 2] = [Color::RED, Color::BLUE];

/// An anchor that follows the text is turned over in right-to-left text and a physical one stays,
/// in each gradient and in one that has an anchor of each kind; what is no anchor is kept.
pub(crate) fn a_gradient_resolves_the_anchors_that_follow_the_text() {
    let along = LinearGradient::along_text(RAMP).tile_mode(TileMode::Mirror);
    let physical = |begin, end| LinearGradient::new(begin, end, RAMP).tile_mode(TileMode::Mirror);
    assert_eq!(
        along.clone().resolve(Ltr),
        physical(Alignment::CENTER_LEFT, Alignment::CENTER_RIGHT)
    );
    assert_eq!(
        along.resolve(Rtl),
        physical(Alignment::CENTER_RIGHT, Alignment::CENTER_LEFT)
    );

    let mixed = LinearGradient::<AlignmentGeometry>::new(
        Alignment::TOP_LEFT.into(),
        AlignmentDirectional::BOTTOM_END.into(),
        RAMP,
    );
    let turned = mixed.resolve(Rtl);
    assert_eq!(
        (turned.begin, turned.end),
        (Alignment::TOP_LEFT, Alignment::BOTTOM_LEFT)
    );

    let radial = RadialGradient::new(AlignmentDirectional::TOP_START, 0.5, RAMP)
        .focal(AlignmentDirectional::new(0.5, 0.25))
        .focal_radius(0.125);
    let turned = RadialGradient::new(Alignment::TOP_RIGHT, 0.5, RAMP)
        .focal(Alignment::new(-0.5, 0.25))
        .focal_radius(0.125);
    assert_eq!(radial.resolve(Rtl), turned);

    // The angles keep their sense; the center moves.
    let sweep = SweepGradient::new(AlignmentDirectional::CENTER_END, RAMP).angles(0.5, 1.5);
    let turned = SweepGradient::new(Alignment::CENTER_LEFT, RAMP).angles(0.5, 1.5);
    assert_eq!(sweep.resolve(Rtl), turned);
}

/// A gradient of physical anchors and one of anchors that follow the text both become a
/// `Gradient` of either, and resolve as they were.
pub(crate) fn a_gradient_of_either_kind_of_anchor_becomes_one_of_both() {
    let physical = LinearGradient::diagonal(RAMP);
    let either = Gradient::<AlignmentGeometry>::from(physical.clone());
    for direction in [Ltr, Rtl] {
        assert_eq!(
            either.clone().resolve(direction),
            Gradient::from(physical.clone())
        );
    }
    let along = LinearGradient::along_text(RAMP);
    let either = Gradient::<AlignmentGeometry>::from(along.clone());
    let following = Gradient::<AlignmentDirectional>::from(along.clone());
    assert_eq!(either.ramp(), &along.ramp);
    for direction in [Ltr, Rtl] {
        let resolved = Gradient::from(along.clone().resolve(direction));
        assert_eq!(either.clone().resolve(direction), resolved);
        assert_eq!(following.clone().resolve(direction), resolved);
        // Resolved, it is a gradient a decoration paints.
        let decoration = BoxDecoration::<f64>::with_gradient(resolved.clone());
        assert_eq!(decoration.gradient.as_deref(), Some(&resolved));
    }
}

/// An image held to the end of its box is held to its left in right-to-left text, with its other
/// settings as they were.
pub(crate) fn a_decoration_image_resolves_its_alignment() {
    let red = Image::solid_color(1, 1, Color::RED);
    let image = || DecorationImage::new(red.clone()).with_opacity(0.5);
    let held = image().with_alignment(AlignmentDirectional::BOTTOM_END);
    assert_eq!(
        held.clone().resolve(Rtl),
        image().with_alignment(Alignment::BOTTOM_LEFT)
    );
    let either = DecorationImage::<AlignmentGeometry>::from(held);
    assert_eq!(
        either.resolve(Ltr),
        image().with_alignment(Alignment::BOTTOM_RIGHT)
    );
}

//! Decorations, gradients and images that follow the text direction (ADR-0579).

use flui_foundation::TextDirection::{Ltr, Rtl};
use flui_foundation::geometry::{Offset, Radius};
use flui_painting::paint::{Image, TileMode};
use flui_painting::styling::{
    Border, BorderDirectional, BorderRadius, BorderRadiusDirectional, BorderSide, BorderStyle,
    BoxDecoration, BoxShadow, Color, DecorationGeometry, DecorationImage, Gradient, LinearGradient,
    RadialGradient, SweepGradient,
};
use flui_painting::{Alignment, AlignmentDirectional, AlignmentGeometry, BoxShape};

const RAMP: [Color; 2] = [Color::RED, Color::BLUE];

/// An anchor that follows the text is turned over in right-to-left text and a physical one stays,
/// in each gradient and in one that has an anchor of each kind; what is no anchor is kept.
#[test]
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
#[test]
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
#[test]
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

/// A logical decoration resolves every part that has a side and keeps the others.
#[test]
pub(crate) fn a_logical_decoration_resolves_every_part() {
    let rule = |width| Some(BorderSide::new(Color::GREEN, width, BorderStyle::Solid));
    let radius = |radius| Radius::circular(radius);
    let shadow = BoxShadow::new(Color::BLACK, Offset::new(3.0, 1.0), 2.0, 0.0);
    let red = Image::solid_color(1, 1, Color::RED);
    let image = DecorationImage::new(red);
    let logical = BoxDecoration::<f64, _>::directional()
        .set_color(Some(Color::BLUE))
        .set_box_shadow(Some(vec![shadow]))
        .set_shape(BoxShape::Circle)
        .border(BorderDirectional::new(
            rule(1.0),
            rule(2.0),
            rule(3.0),
            rule(4.0),
        ))
        .border_radius(BorderRadiusDirectional {
            top_start: radius(1.0),
            top_end: radius(2.0),
            bottom_start: radius(3.0),
            bottom_end: radius(4.0),
        })
        .border_gradient(LinearGradient::along_text(RAMP))
        .gradient(LinearGradient::along_text(RAMP))
        .image(image.clone().with_alignment(AlignmentDirectional::TOP_END));
    let physical = BoxDecoration::with_color(Color::BLUE)
        .set_box_shadow(Some(vec![shadow]))
        .set_shape(BoxShape::Circle)
        .set_border(Some(Border::new(
            rule(2.0),
            rule(1.0),
            rule(4.0),
            rule(3.0),
        )))
        .set_border_radius(Some(BorderRadius {
            top_left: radius(2.0),
            top_right: radius(1.0),
            bottom_left: radius(4.0),
            bottom_right: radius(3.0),
        }))
        .set_gradient(Some(
            LinearGradient::new(Alignment::CENTER_RIGHT, Alignment::CENTER_LEFT, RAMP).into(),
        ))
        .set_border_gradient(Some(
            LinearGradient::new(Alignment::CENTER_RIGHT, Alignment::CENTER_LEFT, RAMP).into(),
        ));
    let mut expected = physical.clone();
    expected.image = Some(Box::new(image.with_alignment(Alignment::TOP_LEFT)));
    assert_eq!(logical.resolve(Rtl), expected);

    let either = DecorationGeometry::from(logical);
    assert_eq!(either.resolve_with(|| Rtl), expected);
    // A physical one asks for no direction, and its parts stay in a logical one.
    let either = DecorationGeometry::from(physical.clone());
    assert_eq!(either.resolve_with(|| unreachable!()), physical);
    let kept = BoxDecoration::<f64, _>::directional()
        .border(physical.border.expect("set above"))
        .border_radius(physical.border_radius.expect("set above"))
        .resolve(Rtl);
    assert_eq!(
        (kept.border, kept.border_radius),
        (physical.border, physical.border_radius)
    );
}

/// The frame of a decoration costs a physical one nothing: 312 bytes, as before it had one, the
/// word of its border gradient included.
#[test]
pub(crate) fn a_physical_decoration_keeps_its_size() {
    let size = size_of::<BoxDecoration>();
    assert!(size <= 312, "a BoxDecoration takes {size} bytes");
}

/// A physical decoration is stored as it was before it had a frame, so a stored one reads back,
/// and a logical one is stored too.
#[cfg(feature = "serde")]
#[test]
pub(crate) fn a_decoration_is_stored_in_either_frame() {
    // Written by the form a decoration had before it named a frame, and before a border had a
    // gradient: it reads back, and is written with the field it has gained.
    let stored = r#"{"color":null,"image":null,"border":{"top":null,"right":null,"bottom":null,"left":{"color":{"srgb":[0.0,1.0,0.0],"alpha":1.0},"width":2.0,"style":"Solid","stroke_align":0.0}},"border_radius":{"top_left":{"x":3.0,"y":3.0},"top_right":{"x":0.0,"y":0.0},"bottom_right":{"x":0.0,"y":0.0},"bottom_left":{"x":0.0,"y":0.0}},"box_shadow":null,"gradient":{"Linear":{"begin":{"x":-1.0,"y":-1.0},"end":{"x":1.0,"y":0.0},"ramp":{"stops":[{"at":0.0,"color":{"srgb":[1.0,0.0,0.0],"alpha":1.0}},{"at":1.0,"color":{"srgb":[0.0,0.0,1.0],"alpha":1.0}}],"color_space":"Oklab","alpha":"Premultiplied"},"tile_mode":"Clamp"}},"shape":"Rectangle"}"#;
    let rule = Some(BorderSide::new(Color::GREEN, 2.0, BorderStyle::Solid));
    let physical = BoxDecoration::<f64>::with_gradient(
        LinearGradient::new(Alignment::TOP_LEFT, Alignment::CENTER_RIGHT, RAMP).into(),
    )
    .set_border(Some(Border::new(None, None, None, rule)))
    .set_border_radius(Some(BorderRadius {
        top_left: Radius::circular(3.0),
        ..BorderRadius::default()
    }));
    let back: BoxDecoration = serde_json::from_str(stored).expect("a stored one reads back");
    assert_eq!(back, physical);
    let json = serde_json::to_string(&physical).expect("a decoration serializes");
    let written = stored.replace(
        r#","border_radius""#,
        r#","border_gradient":null,"border_radius""#,
    );
    assert_eq!(json, written);

    let logical = BoxDecoration::<f64, _>::directional()
        .border(BorderDirectional::new(rule, None, None, None))
        .gradient(LinearGradient::along_text(RAMP));
    let either = DecorationGeometry::from(logical);
    let json = serde_json::to_string(&either).expect("a logical decoration serializes");
    let back: DecorationGeometry = serde_json::from_str(&json).expect("it reads back");
    assert_eq!(back, either);
}

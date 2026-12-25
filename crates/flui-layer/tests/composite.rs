//! What a group's composite answers its readers (ADR-0447 §3).

use flui_layer::{GroupComposite, OpacityLayer};
use flui_painting::paint::BlendMode;

/// Modes that leave the destination as it is under a transparent source, and modes that do not.
const KEEPING: [BlendMode; 4] = [
    BlendMode::SrcOver,
    BlendMode::Multiply,
    BlendMode::Dst,
    BlendMode::DstOut,
];
const CHANGING: [BlendMode; 4] = [
    BlendMode::Clear,
    BlendMode::Src,
    BlendMode::SrcIn,
    BlendMode::DstIn,
];

/// Each of the three opens a group.
#[test]
fn a_composite_is_the_identity_only_at_full_alpha_source_over_and_not_isolated() {
    let source_over = GroupComposite::new(1.0, BlendMode::SrcOver);
    assert_eq!(source_over, GroupComposite::IDENTITY);
    assert!(source_over.is_identity());
    for other in [
        GroupComposite::new(1.0_f64.next_down(), BlendMode::SrcOver),
        GroupComposite::new(1.0, BlendMode::Multiply),
        GroupComposite::new(1.0, BlendMode::Src),
        source_over.isolated(),
    ] {
        assert!(!other.is_identity(), "{other:?}");
    }
}

/// An isolation gives the content a target and changes none of its pixels.
#[test]
fn an_isolated_composite_at_full_alpha_draws_as_recorded() {
    let source_over = GroupComposite::new(1.0, BlendMode::SrcOver);
    assert!(source_over.draws_as_recorded() && source_over.isolated().draws_as_recorded());
    assert!(source_over.isolated().is_isolated() && !source_over.is_isolated());
    for changed in [
        GroupComposite::new(0.5, BlendMode::SrcOver).isolated(),
        GroupComposite::new(1.0, BlendMode::Multiply).isolated(),
    ] {
        assert!(!changed.draws_as_recorded(), "{changed:?}");
    }
}

/// An alpha of 0 hides a group only where the mode then leaves the page as it is.
#[test]
fn a_composite_is_hidden_at_alpha_zero_under_a_mode_that_keeps_the_destination() {
    for blend in KEEPING {
        let [none, some] = [0.0, 0.1].map(|alpha| GroupComposite::new(alpha, blend));
        assert!(none.is_hidden() && none.isolated().is_hidden(), "{blend:?}");
        assert!(!some.is_hidden(), "{blend:?}");
        assert!(!none.reaches_past_its_content(), "{blend:?}");
    }
    for blend in CHANGING {
        let none = GroupComposite::new(0.0, blend);
        assert!(
            !none.is_hidden() && none.reaches_past_its_content(),
            "{blend:?}"
        );
    }
}

/// Under a mode that reads no colour of the group, its content is not seen at any alpha.
#[test]
fn content_is_seen_at_the_alpha_unless_its_mode_shows_no_colour_of_it() {
    for blend in [
        BlendMode::Clear,
        BlendMode::Dst,
        BlendMode::DstIn,
        BlendMode::DstOut,
    ] {
        assert_eq!(
            GroupComposite::new(0.5, blend).shown_alpha(),
            0.0,
            "{blend:?}"
        );
    }
    for blend in [BlendMode::SrcOver, BlendMode::Multiply, BlendMode::DstAtop] {
        assert_eq!(
            GroupComposite::new(0.5, blend).shown_alpha(),
            0.5,
            "{blend:?}"
        );
    }
}

/// Every alpha a layer or an effect is built from comes to one in range, and one that is not a number
/// hides.
#[test]
fn an_alpha_that_is_not_a_number_hides() {
    for (stated, alpha) in [
        (f64::NAN, 0.0),
        (f64::NEG_INFINITY, 0.0),
        (-0.5, 0.0),
        (-0.0, 0.0),
        (0.25, 0.25),
        (1.5, 1.0),
        (f64::INFINITY, 1.0),
    ] {
        let layer = OpacityLayer::new(stated);
        assert_eq!(layer.alpha().to_bits(), f64::to_bits(alpha), "{stated}");
        assert_eq!(layer.composite().is_hidden(), alpha == 0.0, "{stated}");
    }
}

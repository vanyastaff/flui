//! A filter holds no number that is NaN or infinite (ADR-0447 §8).

use flui_painting::paint::{
    ColorAdjustment, ColorMatrix, FilterAmount, FilterLength, NonFiniteParameter, UnitAmount,
};

const NOT_FINITE: [f64; 3] = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// The identity with `cell` in place of the green row's offset.
fn with_cell(cell: f32) -> [f32; 20] {
    let mut values = *ColorMatrix::identity().values();
    values[9] = cell;
    values
}

#[test]
pub(crate) fn a_filter_parameter_that_is_not_finite_is_refused() {
    for number in NOT_FINITE {
        let narrow = number as f32;
        assert_eq!(FilterLength::try_new(number), Err(NonFiniteParameter));
        assert_eq!(FilterAmount::try_new(narrow), Err(NonFiniteParameter));
        assert_eq!(UnitAmount::try_new(narrow), Err(NonFiniteParameter));
        assert_eq!(
            ColorMatrix::try_new(with_cell(narrow)),
            Err(NonFiniteParameter)
        );
    }
    let largest = ColorMatrix::contrast(FilterAmount::new(f32::MAX));
    assert_eq!(
        largest.try_multiply(&largest),
        Err(NonFiniteParameter),
        "a product past the largest number"
    );
    // Two terms of a cell past an `f32` cancel two others.
    let mut row = [0.0; 20];
    row[..4].copy_from_slice(&[f32::MAX, f32::MAX, -f32::MAX, -f32::MAX]);
    let ones = ColorMatrix::new([1.0; 20]);
    assert_eq!(
        ColorMatrix::new(row).try_multiply(&ones),
        Ok(ColorMatrix::new([0.0; 20])),
        "a cell whose terms cancel"
    );
    let half = ColorMatrix::contrast(FilterAmount::new(0.5));
    let product = half.try_multiply(&ColorMatrix::invert());
    assert_eq!(
        product.map(|both| both.apply([1.0, 0.0, 0.5, 1.0])),
        Ok(half.apply(ColorMatrix::invert().apply([1.0, 0.0, 0.5, 1.0])))
    );
}

/// What a wire carries is read by `try_new`: a number that is not finite fails the read.
#[cfg(feature = "serde")]
#[test]
pub(crate) fn a_filter_parameter_that_is_not_finite_fails_its_read() {
    use flui_painting::paint::ImageFilter;

    fn read<T: serde::de::DeserializeOwned>(wire: &impl serde::Serialize) -> Result<T, String> {
        let mut bytes = Vec::new();
        ciborium::into_writer(wire, &mut bytes).expect("a wire value is written");
        ciborium::from_reader(bytes.as_slice()).map_err(|error| error.to_string())
    }
    #[derive(serde::Serialize)]
    enum Wire {
        Blur { sigma_x: f64, sigma_y: f64 },
        Matrix(WireMatrix),
    }
    #[derive(serde::Serialize)]
    struct WireMatrix {
        values: [f32; 20],
    }

    let refusal = NonFiniteParameter.to_string();
    let refused = |result: Result<(), String>, what: &str| {
        let error = result.expect_err(what);
        assert!(error.contains(&refusal), "{what}: {error}");
    };
    for number in NOT_FINITE {
        let narrow = number as f32;
        refused(read::<FilterLength>(&number).map(drop), "a length");
        refused(read::<FilterAmount>(&narrow).map(drop), "an amount");
        refused(read::<UnitAmount>(&narrow).map(drop), "a unit amount");
        let values = with_cell(narrow);
        refused(
            read::<ColorMatrix>(&WireMatrix { values }).map(drop),
            "a matrix",
        );
        let blur = Wire::Blur {
            sigma_x: 2.0,
            sigma_y: number,
        };
        refused(read::<ImageFilter>(&blur).map(drop), "a blur");
        let matrix = Wire::Matrix(WireMatrix { values });
        refused(read::<ImageFilter>(&matrix).map(drop), "a matrix filter");
    }

    // The numbers stand as they did before their types had names.
    let blur = ImageFilter::blur_directional(FilterLength::new(2.0), FilterLength::new(3.0));
    let read_blur = read::<ImageFilter>(&Wire::Blur {
        sigma_x: 2.0,
        sigma_y: 3.0,
    });
    assert_eq!(read_blur.as_ref(), Ok(&blur));
    assert_eq!(read::<ImageFilter>(&blur).as_ref(), Ok(&blur));
    assert_eq!(read::<FilterLength>(&-2.0), Ok(FilterLength::ZERO));
    assert_eq!(read::<UnitAmount>(&2.0), Ok(UnitAmount::ONE));
    let sepia = ColorMatrix::sepia();
    assert_eq!(read::<ColorMatrix>(&sepia), Ok(sepia));
}

#[test]
pub(crate) fn a_negative_length_filters_nothing() {
    for length in [-1.0, -f64::MAX, -0.0] {
        let length = FilterLength::try_new(length).expect("a finite length");
        assert_eq!(length.get().to_bits(), 0.0_f64.to_bits());
    }
    assert_eq!(FilterLength::new(2.5).get(), 2.5);
    assert_eq!(FilterLength::default(), FilterLength::ZERO);
}

#[test]
pub(crate) fn a_unit_amount_past_an_end_is_that_end() {
    for (amount, end) in [
        (1.0, UnitAmount::ONE),
        (1.5, UnitAmount::ONE),
        (f32::MAX, UnitAmount::ONE),
        (0.0, UnitAmount::ZERO),
        (-0.0, UnitAmount::ZERO),
        (-0.5, UnitAmount::ZERO),
        (-f32::MAX, UnitAmount::ZERO),
    ] {
        let held = UnitAmount::new(amount);
        assert_eq!(held.get().to_bits(), end.get().to_bits(), "{amount}");
    }
    assert_eq!(UnitAmount::new(0.25).get(), 0.25);
    // An open range keeps what a unit one cuts.
    assert_eq!(FilterAmount::new(-3.0).get(), -3.0);
}

#[test]
pub(crate) fn every_adjustment_of_a_finite_amount_gives_a_finite_matrix() {
    let amounts = [
        0.0,
        f32::MIN_POSITIVE,
        -f32::MIN_POSITIVE,
        1.0,
        -1.0,
        f32::MAX / 2.0,
        f32::MAX,
        -f32::MAX,
    ];
    for amount in amounts {
        let open = FilterAmount::new(amount);
        let unit = UnitAmount::new(amount);
        for adjustment in [
            ColorAdjustment::Brightness(open),
            ColorAdjustment::Contrast(open),
            ColorAdjustment::Saturation(open),
            ColorAdjustment::HueRotate(open),
            ColorAdjustment::Grayscale(unit),
            ColorAdjustment::Sepia(unit),
            ColorAdjustment::Invert(unit),
            ColorAdjustment::Opacity(unit),
            ColorAdjustment::Matrix(ColorMatrix::contrast(open)),
        ] {
            let matrix = adjustment.to_color_matrix();
            assert!(
                matrix.values().iter().all(|cell| cell.is_finite()),
                "{adjustment:?}: {matrix:?}"
            );
        }
    }
    // Whole turns of the hue leave it where it was.
    let rotated = |degrees| ColorMatrix::hue_rotate(FilterAmount::new(degrees));
    assert_eq!(rotated(450.0), rotated(90.0));
    assert_ne!(rotated(90.0), rotated(45.0));
}

#[test]
pub(crate) fn a_filter_parameter_built_from_nan_panics_naming_try_new() {
    let cases: [(&str, &dyn Fn()); 4] = [
        ("FilterLength::try_new", &|| {
            let _ = FilterLength::new(f64::NAN);
        }),
        ("FilterAmount::try_new", &|| {
            let _ = FilterAmount::new(f32::INFINITY);
        }),
        ("UnitAmount::try_new", &|| {
            let _ = UnitAmount::new(f32::NAN);
        }),
        ("ColorMatrix::try_new", &|| {
            let _ = ColorMatrix::new(with_cell(f32::NEG_INFINITY));
        }),
    ];
    for (names, build) in cases {
        let caught = flui_foundation::panic::catch(build).expect_err(names);
        let message = caught.text().expect("a const panic holds its literal");
        assert!(message.contains(names), "{message}");
        assert!(
            !flui_foundation::panic::is_internal_invariant(message),
            "the author's error, not a defect of FLUI: {message}"
        );
    }
}

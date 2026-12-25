//! FLUI's pointer and keyboard vocabulary refuses what a platform must not publish
//! (non-finite geometry, out-of-range sensors) with a typed error, keeps "no sensor" apart
//! from a reading, and keeps a scroll's unit.

use core::f64::consts::{FRAC_PI_2, PI, TAU};
use core::time::Duration;

use flui_foundation::geometry::{Point, Size};
use flui_platform::EventTime;
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::{
    ContactSize, HoverDistance, InputValueError, PanZoomTransform, PenOrientation, PointerButton,
    PointerButtons, PointerId, PointerKind, PointerMove, PointerPosition, PointerPress,
    PointerRelease, PointerRole, PointerSample, PointerSource, Pressure, Quantity, ScrollDelta,
    ScrollEvent, ScrollPhase, ScrollUnit, TangentialPressure, Twist,
};

use crate::run_table;

const T0: EventTime = EventTime::from_nanos(1_000);

fn mouse() -> PointerSource {
    PointerSource::new(
        PointerId::try_from(1_u64).expect("non-zero"),
        PointerKind::Mouse,
    )
    .with_role(PointerRole::Primary)
}

fn position(x: f64, y: f64) -> PointerPosition {
    PointerPosition::try_new(Point::new(x, y)).expect("a finite position")
}

fn sampled_at(nanos: u64) -> PointerSample {
    PointerSample::new(EventTime::from_nanos(nanos), position(1.0, 2.0))
}

fn non_finite(quantity: Quantity) -> Result<(), InputValueError> {
    Err(InputValueError::NonFinite { quantity })
}

fn a_non_finite_position_is_refused() {
    for (x, y) in [
        (f64::NAN, 0.0),
        (0.0, f64::INFINITY),
        (f64::NEG_INFINITY, 1.0),
    ] {
        assert_eq!(
            PointerPosition::try_new(Point::new(x, y)).map(drop),
            non_finite(Quantity::Position),
            "({x}, {y})"
        );
    }
}

fn a_device_without_a_pressure_sensor_reads_none_not_a_default() {
    let mouse_reading = PointerSample::new(T0, position(1.0, 2.0));
    assert_eq!(mouse_reading.pressure, None);
    let zero = Pressure::try_new(0.0).expect("in range");
    assert_eq!(
        mouse_reading
            .with_pressure(zero)
            .pressure
            .map(Pressure::get),
        Some(0.0)
    );
}

fn a_non_finite_sensor_reading_is_refused() {
    assert_eq!(
        Pressure::try_new(f32::NAN).map(drop),
        non_finite(Quantity::Pressure)
    );
    assert_eq!(
        Pressure::saturating(f32::INFINITY).map(drop),
        non_finite(Quantity::Pressure)
    );
    assert_eq!(
        TangentialPressure::saturating(f32::NAN).map(drop),
        non_finite(Quantity::TangentialPressure)
    );
    assert_eq!(
        Twist::try_new(f64::NAN).map(drop),
        non_finite(Quantity::Twist)
    );
    assert_eq!(
        PenOrientation::try_new(0.5, f64::INFINITY).map(drop),
        non_finite(Quantity::Azimuth)
    );
}

fn an_out_of_range_reading_is_refused_or_saturated() {
    assert!(matches!(
        Pressure::try_new(1.5),
        Err(InputValueError::OutOfRange {
            quantity: Quantity::Pressure,
            ..
        })
    ));
    assert_eq!(Pressure::saturating(1.5).map(Pressure::get), Ok(1.0));
    assert_eq!(Pressure::saturating(-0.5).map(Pressure::get), Ok(0.0));
    assert!(TangentialPressure::try_new(-3.0).is_err());
    assert_eq!(
        TangentialPressure::saturating(-3.0).map(TangentialPressure::get),
        Ok(-1.0)
    );
    assert!(matches!(
        HoverDistance::try_new(1.5),
        Err(InputValueError::OutOfRange {
            quantity: Quantity::HoverDistance,
            ..
        })
    ));
    assert_eq!(
        HoverDistance::saturating(-0.1).map(HoverDistance::get),
        Ok(0.0)
    );
    assert_eq!(
        HoverDistance::saturating(f32::NAN).map(drop),
        non_finite(Quantity::HoverDistance)
    );
    assert!(matches!(
        PenOrientation::try_new(2.0 * PI, 0.0),
        Err(InputValueError::OutOfRange {
            quantity: Quantity::Altitude,
            ..
        })
    ));
}

fn periodic_angles_are_wrapped() {
    let orientation = PenOrientation::try_new(FRAC_PI_2, -FRAC_PI_2).expect("valid");
    assert!((orientation.azimuth().expect("reported azimuth") - 3.0 * FRAC_PI_2).abs() < 1e-12);
    let twist = Twist::try_new(-1e-300).expect("finite").radians();
    assert!((0.0..TAU).contains(&twist), "{twist}");
}

fn partial_pen_orientation_preserves_only_reported_angles() {
    let cases = [
        (
            PenOrientation::try_altitude(0.0).expect("reported altitude"),
            Some(0.0),
            None,
        ),
        (
            PenOrientation::try_altitude(FRAC_PI_2).expect("perpendicular"),
            Some(FRAC_PI_2),
            None,
        ),
        (
            PenOrientation::try_azimuth(-FRAC_PI_2).expect("reported azimuth"),
            None,
            Some(3.0 * FRAC_PI_2),
        ),
        (
            PenOrientation::try_new(FRAC_PI_2, -FRAC_PI_2).expect("both angles"),
            Some(FRAC_PI_2),
            Some(3.0 * FRAC_PI_2),
        ),
    ];
    for (orientation, altitude, azimuth) in cases {
        let sample = PointerSample::new(T0, position(1.0, 2.0)).with_orientation(orientation);
        let reported = sample.orientation.expect("at least one reported angle");
        assert_eq!(reported.altitude(), altitude);
        assert_eq!(reported.azimuth(), azimuth);
        assert_eq!(sample.time, T0);
    }
    assert_eq!(
        PenOrientation::try_altitude(f64::NAN).map(drop),
        non_finite(Quantity::Altitude),
    );
    assert!(matches!(
        PenOrientation::try_altitude(FRAC_PI_2 + 0.001),
        Err(InputValueError::OutOfRange {
            quantity: Quantity::Altitude,
            ..
        }),
    ));
    assert_eq!(
        PenOrientation::try_azimuth(f64::INFINITY).map(drop),
        non_finite(Quantity::Azimuth),
    );
}

fn a_negative_or_non_finite_contact_size_is_refused() {
    assert!(ContactSize::try_new(Size::new(-1.0, 2.0)).is_err());
    assert_eq!(
        ContactSize::try_new(Size::new(f64::NAN, 2.0)).map(drop),
        non_finite(Quantity::ContactSize)
    );
    assert_eq!(
        ContactSize::try_from(Size::new(12.0, 8.0)).map(ContactSize::get),
        Ok(Size::new(12.0, 8.0))
    );
}

fn a_button_event_holds_the_button_after_a_press_and_not_after_a_release() {
    let held = PointerButtons::only(PointerButton::PRIMARY);
    let sample = PointerSample::new(T0, position(0.0, 0.0));
    let press = PointerPress::new(mouse(), PointerButton::SECONDARY, held, sample);
    assert_eq!(press.buttons(), held.with(PointerButton::SECONDARY));
    let release = PointerRelease::new(mouse(), PointerButton::PRIMARY, held, sample);
    assert!(release.buttons().is_empty());
}

fn button_numbers_skip_the_eraser_slot() {
    for refused in [0, 6, 33] {
        assert!(PointerButton::try_from(refused).is_err(), "{refused}");
    }
    assert_eq!(
        PointerButton::try_from(7).map(|button| button.number().get()),
        Ok(7)
    );
    assert_eq!(PointerButton::try_from(5), Ok(PointerButton::FORWARD));
}

fn coalesced_and_predicted_readings_are_ordered_around_the_current_one() {
    let moved = PointerMove::new(mouse(), PointerButtons::NONE, sampled_at(50))
        .with_coalesced(vec![sampled_at(40), sampled_at(10), sampled_at(60)])
        .with_predicted(vec![sampled_at(70), sampled_at(20), sampled_at(55)]);
    let times = |samples: &[PointerSample]| {
        samples
            .iter()
            .map(|sample| sample.time.as_nanos())
            .collect::<Vec<_>>()
    };
    assert_eq!(times(moved.coalesced()), [10, 40]);
    assert_eq!(times(moved.predicted()), [55, 70]);

    // An exact copy of `current` in the history is dropped; a distinct reading at the same
    // time is kept.
    let current = sampled_at(50);
    let elsewhere = PointerSample::new(EventTime::from_nanos(50), position(9.0, 9.0));
    let moved = PointerMove::new(mouse(), PointerButtons::NONE, current)
        .with_coalesced(vec![current, elsewhere]);
    assert_eq!(moved.coalesced(), [elsewhere].as_slice());
}

fn a_scroll_keeps_its_unit() {
    for unit in [ScrollUnit::Lines, ScrollUnit::Pages, ScrollUnit::Pixels] {
        let delta = ScrollDelta::try_new(unit, 4.5, -2.25).expect("finite");
        let scroll = ScrollEvent::new(mouse(), T0, position(5.0, 5.0), delta);
        assert_eq!(
            (scroll.delta.unit(), scroll.delta.x(), scroll.delta.y()),
            (unit, 4.5, -2.25)
        );
    }
}

fn a_non_finite_scroll_delta_is_refused_and_zero_keeps_the_phase() {
    assert_eq!(
        ScrollDelta::try_new(ScrollUnit::Pixels, f64::NAN, 0.0).map(drop),
        non_finite(Quantity::ScrollDelta)
    );
    let ended = ScrollEvent::new(
        mouse(),
        T0,
        position(5.0, 5.0),
        ScrollDelta::zero(ScrollUnit::Pixels),
    )
    .with_phase(ScrollPhase::Ended);
    assert_eq!(ended.phase, Some(ScrollPhase::Ended));
}

fn a_pan_zoom_transform_is_finite_with_a_positive_scale() {
    for scale in [0.0, -2.0] {
        assert!(matches!(
            PanZoomTransform::try_new(scale, 0.0),
            Err(InputValueError::OutOfRange {
                quantity: Quantity::Scale,
                ..
            })
        ));
    }
    assert_eq!(
        PanZoomTransform::try_new(f64::NAN, 0.0).map(drop),
        non_finite(Quantity::Scale)
    );
    assert_eq!(
        PanZoomTransform::try_new(1.0, f64::INFINITY).map(drop),
        non_finite(Quantity::Rotation)
    );
    let transform = PanZoomTransform::try_new(1.5, 0.25).expect("valid");
    assert_eq!((transform.scale(), transform.rotation()), (1.5, 0.25));
    assert_eq!(PanZoomTransform::default(), PanZoomTransform::IDENTITY);
    // Every finite positive scale is valid, a subnormal one included.
    let tiny = f64::MIN_POSITIVE / 4.0;
    assert!(PanZoomTransform::try_new(tiny, 0.0).is_ok());
}

/// A repeat and a key-down with no release are kinds of key-down: the event
/// keeps the one it was built with, and a release carries neither (an
/// auto-repeated release does not compile, `KeyState`'s doctest).
fn a_repeat_and_a_missing_release_are_kinds_of_key_down() {
    for press in [KeyPress::First, KeyPress::AutoRepeat, KeyPress::Unpaired] {
        let down = KeyEvent::new(KeyState::Down(press), Key::character("a"), Code::KeyA, T0);
        assert_eq!(down.state, KeyState::Down(press), "{press:?}");
    }
    let up = KeyEvent::new(KeyState::Up, Key::character("a"), Code::KeyA, T0);
    assert_eq!(up.state, KeyState::Up);
}

/// A dead key is not a named key: it carries the accent it leaves pending.
fn a_dead_key_carries_its_accent_and_no_named_key_spells_it() {
    assert_eq!(NamedKey::from_w3c("Dead"), None);
    assert!(NamedKey::ALL.iter().all(|key| key.as_str() != "Dead"));
    assert_ne!(Key::Dead(Some('´')), Key::Dead(Some('^')));
    assert_ne!(Key::Dead(None), Key::Named(NamedKey::Unidentified));
}

fn character_keys_preserve_nonempty_native_text_and_refuse_empty_text() {
    // The common vocabulary admits native/authored text without applying the
    // Web producer's NFC or single-base grammar, or resolving named spellings.
    for text in ["ḍ̇", "का", "e\u{301}", "ab", "\r", "Enter", "👩\u{200d}💻"] {
        let Key::Character(character) = Key::character(text) else {
            panic!("nonempty native text must remain a character: {text:?}");
        };
        assert_eq!(
            character.as_str(),
            text,
            "native text must remain unchanged"
        );
    }
    assert_eq!(Key::character(""), Key::Named(NamedKey::Unidentified));
    assert_eq!(Key::from(NamedKey::Tab), Key::Named(NamedKey::Tab));
}

fn every_generated_key_is_found_by_its_w3c_spelling() {
    for key in NamedKey::ALL {
        assert_eq!(NamedKey::from_w3c(key.as_str()), Some(*key), "{key:?}");
    }
    for code in Code::ALL {
        assert_eq!(Code::from_w3c(code.as_str()), Some(*code), "{code:?}");
    }
}

fn event_times_subtract_without_underflow() {
    let later = EventTime::from_nanos(5_000);
    assert_eq!(
        later.saturating_duration_since(T0),
        Duration::from_nanos(4_000)
    );
    assert_eq!(T0.saturating_duration_since(later), Duration::ZERO);
}

fn coalescing_preserves_the_latest_dispatch_and_real_history() {
    use flui_platform::input::keyboard::Modifiers;
    let old_current = sampled_at(10);
    let changed_sensor = old_current.with_pressure(Pressure::try_new(0.2).expect("valid pressure"));
    let mut older = PointerMove::new(mouse(), PointerButtons::NONE, old_current)
        .with_coalesced(vec![sampled_at(0), changed_sensor, sampled_at(5)])
        .with_predicted(vec![sampled_at(15)]);
    let mut newer = PointerMove::new(
        mouse(),
        PointerButtons::only(PointerButton::PRIMARY),
        sampled_at(20),
    )
    .with_modifiers(Modifiers::SHIFT)
    .with_coalesced(vec![old_current, changed_sensor, sampled_at(18)])
    .with_predicted(vec![sampled_at(25)]);
    newer
        .try_coalesce_from(&mut older)
        .expect("same pointer metadata");
    assert_eq!(*newer.current(), sampled_at(20));
    assert_eq!(newer.predicted(), &[sampled_at(25)]);
    assert_eq!(newer.buttons, PointerButtons::only(PointerButton::PRIMARY));
    assert_eq!(newer.modifiers, Modifiers::SHIFT);
    assert_eq!(
        newer.coalesced(),
        &[
            sampled_at(0),
            sampled_at(5),
            changed_sensor,
            old_current,
            old_current,
            changed_sensor,
            sampled_at(18)
        ]
    );
}

fn coalescing_transfers_only_checked_history_ownership() {
    use flui_platform::input::keyboard::Modifiers;
    let sensor = sampled_at(20).with_pressure(Pressure::try_new(0.2).expect("pressure"));
    let boundary_sensor = sampled_at(10).with_pressure(Pressure::try_new(0.2).expect("pressure"));
    for (old_time, old_history, new_history, expected) in [
        (10, vec![], vec![], vec![sampled_at(10)]),
        (
            10,
            vec![sampled_at(0), sampled_at(5)],
            vec![sampled_at(15)],
            vec![sampled_at(0), sampled_at(5), sampled_at(10), sampled_at(15)],
        ),
        (
            10,
            vec![boundary_sensor],
            vec![sampled_at(10), boundary_sensor],
            vec![
                boundary_sensor,
                sampled_at(10),
                sampled_at(10),
                boundary_sensor,
            ],
        ),
        (
            10,
            vec![sampled_at(0)],
            vec![sampled_at(5), sampled_at(15)],
            vec![sampled_at(0), sampled_at(5), sampled_at(10), sampled_at(15)],
        ),
        (
            20,
            vec![sampled_at(10), sensor],
            vec![sampled_at(10), sensor],
            vec![sampled_at(10), sampled_at(10), sensor, sensor],
        ),
        (
            30,
            vec![sampled_at(10), sampled_at(20), sensor, sampled_at(25)],
            vec![sampled_at(5)],
            vec![sampled_at(5), sampled_at(10), sensor],
        ),
    ] {
        let mut older = PointerMove::new(mouse(), PointerButtons::NONE, sampled_at(old_time))
            .with_modifiers(Modifiers::ALT)
            .with_coalesced(old_history)
            .with_predicted(vec![sampled_at(40)]);
        let mut newer = PointerMove::new(
            mouse(),
            PointerButtons::only(PointerButton::PRIMARY),
            sampled_at(20),
        )
        .with_modifiers(Modifiers::SHIFT)
        .with_coalesced(new_history)
        .with_predicted(vec![sampled_at(35)]);
        let old_header = older.clone().with_coalesced(vec![]);
        let new_dispatch = newer.clone().with_coalesced(expected);
        newer
            .try_coalesce_from(&mut older)
            .expect("same full pointer identity");
        assert_eq!(older, old_header, "only older measured history transfers");
        assert_eq!(
            newer, new_dispatch,
            "chronology, coarse sensor readings and dispatch metadata survive"
        );
    }
}

/// A move that folds in every earlier one, through a stall of three whole
/// histories, keeps the latest one, in the storage it filled.
fn a_folded_history_keeps_the_latest_readings_in_its_storage() {
    const LIMIT: u64 = PointerMove::COALESCED_HISTORY_LIMIT as u64;
    let moved = |nanos| {
        PointerMove::new(mouse(), PointerButtons::NONE, sampled_at(nanos))
            .with_predicted(vec![sampled_at(nanos + 1)])
    };
    let mut folded = moved(0);
    let mut full = None;
    for nanos in 1..=3 * LIMIT {
        let mut newer = moved(nanos);
        newer
            .try_coalesce_from(&mut folded)
            .expect("same pointer metadata");
        folded = newer;
        if nanos >= LIMIT {
            let storage = folded.coalesced().as_ptr();
            assert_eq!(*full.get_or_insert(storage), storage, "reading {nanos}");
        }
    }
    let latest = (2 * LIMIT..3 * LIMIT).map(sampled_at).collect();
    assert_eq!(folded, moved(3 * LIMIT).with_coalesced(latest));

    // A packet whose own history fills the bound, folded in order and out of it.
    let packet = |from: u64| {
        moved(from + 3 * LIMIT).with_coalesced((from..from + 3 * LIMIT).map(sampled_at).collect())
    };
    for older in [0, 2 * LIMIT, 6 * LIMIT] {
        let mut newer = packet(3 * LIMIT);
        newer
            .try_coalesce_from(&mut packet(older))
            .expect("same pointer metadata");
        let history = newer.coalesced();
        assert_eq!(
            history.len(),
            PointerMove::COALESCED_HISTORY_LIMIT,
            "older {older}"
        );
        assert_eq!(
            history.last(),
            Some(&sampled_at(6 * LIMIT - 1)),
            "older {older}"
        );
    }
}

fn coalescing_refuses_every_pointer_metadata_mismatch_without_mutation() {
    use flui_platform::input::pointer::{DeviceId, MismatchedPointerSource};
    let base = mouse();
    for other in [
        PointerSource::new(PointerId::try_from(2_u64).expect("nonzero"), base.kind)
            .with_role(base.role),
        base.with_device(DeviceId::try_from(3_u64).expect("nonzero")),
        PointerSource::new(base.id, PointerKind::Touch).with_role(base.role),
        base.with_role(PointerRole::Additional),
    ] {
        let mut older = PointerMove::new(other, PointerButtons::NONE, sampled_at(0))
            .with_coalesced(vec![
                sampled_at(0).with_pressure(Pressure::try_new(0.2).expect("pressure")),
            ])
            .with_predicted(vec![sampled_at(10)]);
        let mut newer = PointerMove::new(base, PointerButtons::NONE, sampled_at(20));
        let (before, old_before) = (newer.clone(), older.clone());
        assert_eq!(
            newer.try_coalesce_from(&mut older),
            Err(MismatchedPointerSource)
        );
        assert_eq!(newer, before);
        assert_eq!(older, old_before, "refusal retains both owned histories");
    }
}

fn coalescing_keeps_distinct_current_time_readings_and_excludes_future_history() {
    let current = sampled_at(20);
    let same_time_sensor = current.with_pressure(Pressure::try_new(0.5).expect("valid pressure"));
    let mut older = PointerMove::new(mouse(), PointerButtons::NONE, sampled_at(30))
        .with_coalesced(vec![sampled_at(10), current, same_time_sensor]);
    let mut newer = PointerMove::new(mouse(), PointerButtons::NONE, current)
        .with_coalesced(vec![sampled_at(10)]);
    newer
        .try_coalesce_from(&mut older)
        .expect("same pointer metadata");
    assert_eq!(
        newer.coalesced(),
        &[sampled_at(10), sampled_at(10), same_time_sensor]
    );
    assert_eq!(*newer.current(), current);
}

fn position_mapping_preserves_readings_and_refuses_partial_output() {
    let sample = |x| {
        PointerSample::new(T0, position(x, 2.0))
            .with_pressure(Pressure::try_new(0.4).expect("pressure"))
            .with_orientation(PenOrientation::try_altitude(0.3).expect("orientation"))
            .with_twist(Twist::try_new(0.2).expect("twist"))
    };
    let movement = PointerMove::new(
        mouse(),
        PointerButtons::only(PointerButton::SECONDARY),
        sample(1.0),
    )
    .with_modifiers(flui_platform::input::keyboard::Modifiers::SHIFT)
    .with_coalesced(vec![sample(0.0)])
    .with_predicted(vec![sample(2.0)]);
    let original = movement.clone();
    for failed_x in [0.0, 1.0, 2.0] {
        let refused = movement.try_map_positions(|reading| {
            if reading.get().x == failed_x {
                Err("position cannot be represented")
            } else {
                Ok(position(1e20, 2.0))
            }
        });
        assert_eq!(refused, Err("position cannot be represented"));
        assert_eq!(movement, original, "refusal leaves the source deliverable");

        let mapped = movement
            .try_map_positions(|_| Ok::<_, InputValueError>(position(1e20, 2.0)))
            .expect("later complete mapping succeeds");
        let mut expected_sample = sample(1.0);
        expected_sample.position = position(1e20, 2.0);
        assert_eq!(mapped.current(), &expected_sample);
        assert_eq!(mapped.coalesced(), &[expected_sample]);
        assert_eq!(mapped.predicted(), &[expected_sample]);
        assert_eq!(mapped.pointer, original.pointer);
        assert_eq!(mapped.buttons, original.buttons);
        assert_eq!(mapped.modifiers, original.modifiers);
        assert_eq!(
            movement, original,
            "successful mapping also preserves source"
        );
    }
}

/// A movement kept from another conversion, or left by a refused one, says
/// nothing of the next: mapping into it answers what mapping afresh does.
fn mapping_into_a_kept_movement_answers_what_mapping_afresh_does() {
    let mouse_move = |xs: &[f64], buttons| {
        let (current, history) = xs.split_last().expect("a current reading");
        let at = |x: &f64| PointerSample::new(T0, position(*x, 2.0));
        PointerMove::new(mouse(), buttons, at(current))
            .with_coalesced(history.iter().map(at).collect())
            .with_predicted(history.iter().map(at).collect())
    };
    let doubled = |reading: PointerPosition| {
        let at = reading.get();
        if at.x < 0.0 {
            Err("position cannot be represented")
        } else {
            Ok(position(at.x * 2.0, at.y))
        }
    };
    let secondary = PointerButtons::only(PointerButton::SECONDARY);
    let mut kept = mouse_move(&[7.0, 8.0], PointerButtons::NONE);
    for (case, movement) in [
        (
            "longer",
            mouse_move(&[1.0, 2.0, 3.0, 4.0], secondary)
                .with_modifiers(flui_platform::input::keyboard::Modifiers::SHIFT),
        ),
        ("shorter", mouse_move(&[5.0, 6.0], PointerButtons::NONE)),
        ("refused", mouse_move(&[5.0, -1.0, 6.0], secondary)),
        ("without history", mouse_move(&[9.0], secondary)),
    ] {
        let afresh = movement.try_map_positions(doubled);
        let reused = movement.try_map_positions_into(&mut kept, doubled);
        assert_eq!(reused.map(|()| kept.clone()), afresh, "{case}");
    }
}

#[test]
fn input_vocabulary_contract() {
    run_table(
        "input_vocabulary_contract",
        &[
            (
                "mapping_into_a_kept_movement_answers_what_mapping_afresh_does",
                mapping_into_a_kept_movement_answers_what_mapping_afresh_does,
            ),
            (
                "position_mapping_preserves_readings_and_refuses_partial_output",
                position_mapping_preserves_readings_and_refuses_partial_output,
            ),
            (
                "a_non_finite_position_is_refused",
                a_non_finite_position_is_refused,
            ),
            (
                "a_device_without_a_pressure_sensor_reads_none_not_a_default",
                a_device_without_a_pressure_sensor_reads_none_not_a_default,
            ),
            (
                "a_non_finite_sensor_reading_is_refused",
                a_non_finite_sensor_reading_is_refused,
            ),
            (
                "an_out_of_range_reading_is_refused_or_saturated",
                an_out_of_range_reading_is_refused_or_saturated,
            ),
            ("periodic_angles_are_wrapped", periodic_angles_are_wrapped),
            (
                "partial_pen_orientation_preserves_only_reported_angles",
                partial_pen_orientation_preserves_only_reported_angles,
            ),
            (
                "a_negative_or_non_finite_contact_size_is_refused",
                a_negative_or_non_finite_contact_size_is_refused,
            ),
            (
                "a_button_event_holds_the_button_after_a_press_and_not_after_a_release",
                a_button_event_holds_the_button_after_a_press_and_not_after_a_release,
            ),
            (
                "button_numbers_skip_the_eraser_slot",
                button_numbers_skip_the_eraser_slot,
            ),
            (
                "coalesced_and_predicted_readings_are_ordered_around_the_current_one",
                coalesced_and_predicted_readings_are_ordered_around_the_current_one,
            ),
            ("a_scroll_keeps_its_unit", a_scroll_keeps_its_unit),
            (
                "a_non_finite_scroll_delta_is_refused_and_zero_keeps_the_phase",
                a_non_finite_scroll_delta_is_refused_and_zero_keeps_the_phase,
            ),
            (
                "a_pan_zoom_transform_is_finite_with_a_positive_scale",
                a_pan_zoom_transform_is_finite_with_a_positive_scale,
            ),
            (
                "a_pan_zoom_event_is_always_a_trackpad_gesture",
                a_pan_zoom_event_is_always_a_trackpad_gesture,
            ),
            (
                "a_repeat_and_a_missing_release_are_kinds_of_key_down",
                a_repeat_and_a_missing_release_are_kinds_of_key_down,
            ),
            (
                "a_dead_key_carries_its_accent_and_no_named_key_spells_it",
                a_dead_key_carries_its_accent_and_no_named_key_spells_it,
            ),
            (
                "character_keys_preserve_nonempty_native_text_and_refuse_empty_text",
                character_keys_preserve_nonempty_native_text_and_refuse_empty_text,
            ),
            (
                "every_generated_key_is_found_by_its_w3c_spelling",
                every_generated_key_is_found_by_its_w3c_spelling,
            ),
            (
                "event_times_subtract_without_underflow",
                event_times_subtract_without_underflow,
            ),
            (
                "coalescing_preserves_the_latest_dispatch_and_real_history",
                coalescing_preserves_the_latest_dispatch_and_real_history,
            ),
            (
                "coalescing_refuses_every_pointer_metadata_mismatch_without_mutation",
                coalescing_refuses_every_pointer_metadata_mismatch_without_mutation,
            ),
            (
                "a_folded_history_keeps_the_latest_readings_in_its_storage",
                a_folded_history_keeps_the_latest_readings_in_its_storage,
            ),
            (
                "coalescing_transfers_only_checked_history_ownership",
                coalescing_transfers_only_checked_history_ownership,
            ),
            (
                "coalescing_keeps_distinct_current_time_readings_and_excludes_future_history",
                coalescing_keeps_distinct_current_time_readings_and_excludes_future_history,
            ),
        ],
    );
}

/// A pan/zoom event is a trackpad's, whatever pointer info it was built from.
fn a_pan_zoom_event_is_always_a_trackpad_gesture() {
    use flui_platform::input::pointer::{PanZoomEvent, PanZoomPhase};
    let event = PanZoomEvent::new(mouse(), T0, position(1.0, 1.0), PanZoomPhase::Start);
    assert_eq!(event.pointer().kind, PointerKind::Trackpad);
}

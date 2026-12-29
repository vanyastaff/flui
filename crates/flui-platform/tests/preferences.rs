use flui_foundation::geometry::{DevicePixelRatio, Size};
use flui_platform::{InvalidPreference, MotionPreference, SystemPreferences};

fn native_mouse_geometry_preserves_full_area_and_half_extents() {
    use flui_platform::{GestureGeometry, NativeMouseGeometry};

    let ratio = DevicePixelRatio::try_new(2.0).expect("valid scale");
    let observed = NativeMouseGeometry::try_new(Size::new(12, 8), Size::new(6, 2), ratio)
        .expect("native geometry");
    let projected = GestureGeometry::from_native_mouse(&observed).expect("projection");
    assert_eq!(
        projected.mouse_double_click_area(),
        Some(Size::new(6.0, 4.0))
    );
    assert_eq!(projected.mouse_drag_tolerance(), Some(Size::new(3.0, 1.0)));
    assert_eq!(projected.pixel_ratio(), ratio);

    let zero = NativeMouseGeometry::try_new(Size::new(0, 8), Size::new(6, 0), ratio)
        .expect("zero axes are observations");
    let projected = GestureGeometry::from_native_mouse(&zero).expect("zero projection");
    assert_eq!(
        projected.mouse_double_click_area(),
        Some(Size::new(0.0, 4.0))
    );
    assert_eq!(projected.mouse_drag_tolerance(), Some(Size::new(3.0, 0.0)));
    assert!(NativeMouseGeometry::try_new(Size::new(-1, 8), Size::new(6, 2), ratio).is_err());

    // At the smallest ratio a screen can have, a native size stays finite.
    let extreme =
        NativeMouseGeometry::try_new(Size::new(1, 1), Size::new(1, 1), DevicePixelRatio::MIN)
            .expect("finite native observation");
    assert_eq!(
        GestureGeometry::from_native_mouse(&extreme)
            .expect("a finite projection")
            .mouse_double_click_area(),
        Some(Size::new(32.0, 32.0))
    );
}

fn native_gesture_timings_remain_independent() {
    use flui_platform::GesturePreferences;
    use std::time::Duration;

    let observed = GesturePreferences::default()
        .with_double_click_interval(Duration::from_millis(900))
        .with_double_tap_interval(Duration::from_millis(300));
    assert_eq!(
        observed.double_click_interval(),
        Some(Duration::from_millis(900))
    );
    assert_eq!(
        observed.double_tap_interval(),
        Some(Duration::from_millis(300))
    );
    assert!(
        GesturePreferences::default()
            .double_tap_interval()
            .is_none()
    );
}

fn native_touch_geometry_projects_each_context_and_refuses_overflow() {
    use flui_platform::{GestureGeometry, NativeTouchGeometry};
    for density in [1.0, 2.0, 3.0] {
        let native = NativeTouchGeometry::try_new(
            12,
            30,
            60,
            9000,
            DevicePixelRatio::try_new(density).expect("density"),
        )
        .expect("native touch geometry");
        let projected = GestureGeometry::from_native_touch(&native).expect("projection");
        assert_eq!(
            projected.touch_slop().expect("touch slop").get(),
            12.0 / density
        );
        assert_eq!(
            projected
                .touch_double_tap_slop()
                .expect("double tap slop")
                .get(),
            30.0 / density
        );
        let speeds = projected.fling_speeds().expect("fling speeds");
        assert_eq!(
            (speeds.min(), speeds.max()),
            (60.0 / density, 9000.0 / density)
        );
        assert!(projected.mouse_double_click_area().is_none());
    }
    // At the smallest ratio a screen can have, a native distance stays finite.
    let native = NativeTouchGeometry::try_new(1, 1, 1, 2, DevicePixelRatio::MIN)
        .expect("native observation");
    assert!(GestureGeometry::from_native_touch(&native).is_ok());
    assert!(NativeTouchGeometry::try_new(-1, 0, 1, 2, DevicePixelRatio::ONE).is_err());
    assert!(NativeTouchGeometry::try_new(0, 0, 2, 1, DevicePixelRatio::ONE).is_err());
}

fn gesture_geometry_refuses_invalid_distances_and_speeds() {
    use flui_platform::{Distance, FlingSpeeds, GestureGeometry};

    for value in [f64::NAN, f64::INFINITY, -1.0] {
        assert_eq!(Distance::try_new(value), Err(InvalidPreference::Distance));
        assert_eq!(
            FlingSpeeds::try_new(value, 10.0),
            Err(InvalidPreference::Speed)
        );
        assert_eq!(
            FlingSpeeds::try_new(1.0, value),
            Err(InvalidPreference::Speed)
        );
        assert!(
            GestureGeometry::new(DevicePixelRatio::ONE)
                .with_mouse_double_click_area(Size::new(value, 1.0))
                .is_err()
        );
        assert!(
            GestureGeometry::new(DevicePixelRatio::ONE)
                .with_mouse_drag_tolerance(Size::new(1.0, value))
                .is_err()
        );
    }
    assert!(Distance::try_new(0.0).is_ok());
    assert_eq!(
        FlingSpeeds::try_new(0.0, 1.0),
        Err(InvalidPreference::Speed)
    );
    assert_eq!(
        FlingSpeeds::try_new(10.0, 1.0),
        Err(InvalidPreference::FlingRange)
    );
    let speeds = FlingSpeeds::try_new(50.0, 8000.0).expect("valid speeds");
    assert_eq!((speeds.min(), speeds.max()), (50.0, 8000.0));
}

fn preferred_language_identity_preserves_variants_and_extensions() {
    use flui_platform::Locale;
    for (tag, language, region) in [
        ("ca-ES-valencia", "ca", Some("ES")),
        ("en-US-u-hc-h12", "en", Some("US")),
        ("sl-rozaj-biske", "sl", None),
    ] {
        let locale = Locale::from_language_tag(tag).expect("well-formed preferred language");
        assert_eq!(locale.language(), language, "{tag}");
        assert_eq!(
            locale.country(),
            region,
            "a variant must not become the region: {tag}"
        );
        assert_eq!(
            locale.to_language_tag(),
            tag,
            "preference identity must not truncate subtags"
        );
        assert_ne!(
            locale,
            Locale::try_new(language, region).expect("valid base locale"),
            "variant/extension identity must survive resource matching"
        );
    }
}

fn malformed_preferred_language_tags_are_refused() {
    for tag in [
        "",
        "en--US",
        "en-",
        "-US",
        "en-US-!",
        "english?",
        "en-1234-1234",
        "en-u-ca-gregory-u-hc-h12",
        "x-private-",
        "x-toolongpart",
    ] {
        assert!(
            flui_platform::Locale::from_language_tag(tag).is_none(),
            "invalid tag accepted: {tag}"
        );
    }
}

fn deprecated_subtags_canonicalize_everywhere_a_locale_is_built() {
    use flui_platform::Locale;
    for (old, current) in [("in", "id"), ("iw", "he"), ("ji", "yi")] {
        let authored = Locale::try_new(old, None::<&str>).expect("legacy language");
        let parsed: Locale = old.parse().expect("legacy language tag");
        let preferred = Locale::try_new(current, None::<&str>).expect("preferred language");
        let mut identities = rustc_hash::FxHashSet::default();
        identities.insert(authored);
        assert!(identities.contains(&preferred));
        assert_eq!(parsed, preferred);
        #[cfg(feature = "serde")]
        {
            let decoded: Locale = serde_json::from_value(serde_json::Value::String(old.to_owned()))
                .expect("legacy serialized tag");
            assert_eq!(decoded, preferred);
        }
    }
    for (old, current) in [
        ("BU", "MM"),
        ("DD", "DE"),
        ("FX", "FR"),
        ("TP", "TL"),
        ("YD", "YE"),
        ("ZR", "CD"),
    ] {
        assert_eq!(
            Locale::try_new("en", Some(old)),
            Locale::try_new("en", Some(current))
        );
    }
    for (language, country, script) in [
        ("en-US", None, None),
        ("en", Some("Latn"), None),
        ("en", None, Some("US")),
        ("", None, None),
    ] {
        assert!(Locale::with_script(language, country, script).is_err());
    }
    let full: Locale = "iw-Hebr-BU-u-ca-hebrew".parse().expect("full legacy tag");
    assert_eq!(full.to_language_tag(), "he-Hebr-MM-u-ca-hebrew");
    for (input, expected) in [
        ("EN_latn_us", "en-Latn-US"),
        ("x-PRIVATE", "x-private"),
        ("i-klingon", "i-klingon"),
    ] {
        assert_eq!(
            input.parse::<Locale>().expect("valid tag").to_string(),
            expected
        );
    }
    #[cfg(feature = "serde")]
    {
        let encoded = serde_json::to_string(&full).expect("serialize language identity");
        assert_eq!(encoded, "\"he-Hebr-MM-u-ca-hebrew\"");
        assert_eq!(
            serde_json::from_str::<Locale>(&encoded).expect("deserialize complete identity"),
            full
        );
        assert!(serde_json::from_str::<Locale>("\"en--US\"").is_err());
    }
}

fn motion_duration_observations_preserve_their_meaning() {
    for zero in [0.0, -0.0] {
        assert_eq!(
            MotionPreference::from_duration_scale(zero),
            Ok(MotionPreference::Reduce)
        );
    }
    assert_eq!(
        MotionPreference::from_duration_scale(1.0),
        Ok(MotionPreference::NoPreference)
    );
    for scaled in [f64::from_bits(1), 0.5, 2.0, f64::MAX] {
        assert!(matches!(
            MotionPreference::from_duration_scale(scaled),
            Ok(MotionPreference::Scaled(_))
        ));
    }
    for invalid in [-1.0, f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
        assert_eq!(
            MotionPreference::from_duration_scale(invalid),
            Err(InvalidPreference::DurationScale)
        );
    }
}

fn invalid_text_observations_cannot_enter_a_snapshot() {
    for invalid in [
        0.0,
        -0.0,
        -1.0,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NAN,
        f64::from_bits(1),
        (1.0_f64 / 64.0).next_down(),
        64.0_f64.next_up(),
        f64::MAX,
    ] {
        assert_eq!(
            SystemPreferences::default().with_text_scale(invalid),
            Err(InvalidPreference::TextScale)
        );
    }
    for valid in [1.0 / 64.0, 0.5, 1.0, 2.0, 64.0] {
        assert!(SystemPreferences::default().with_text_scale(valid).is_ok());
    }
}

/// A colour enters a snapshot only as finite sRGB components and alpha in
/// `0..=1`; negative zero reads as zero, so the same colour compares equal
/// however a host spelled it. Fails if any out-of-range or non-finite
/// component is admitted, or a component is clamped instead of refused.
fn an_accent_colour_enters_only_as_finite_srgb_in_range() {
    use flui_platform::SrgbColor;

    let valid = [0.0, 0.25, 1.0];
    let invalid = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -f64::MIN_POSITIVE,
        1.0_f64.next_up(),
        255.0,
    ];
    for bad in invalid {
        for position in 0..4 {
            let mut components = valid.iter().copied().chain([1.0]).collect::<Vec<f64>>();
            components[position] = bad;
            assert_eq!(
                SrgbColor::try_new(components[0], components[1], components[2], components[3]),
                Err(InvalidPreference::Color),
                "{bad} as component {position} is refused, not clamped"
            );
        }
    }
    let color = SrgbColor::try_new(0.0, 0.25, 1.0, 0.5).expect("in range");
    assert_eq!(color.to_array(), [0.0, 0.25, 1.0, 0.5]);
    assert_eq!(
        SrgbColor::try_new(-0.0, 0.25, 1.0, 0.5),
        Ok(color),
        "negative zero is zero"
    );
    assert!(
        SrgbColor::try_new(-0.0, 0.0, 0.0, 1.0)
            .expect("in range")
            .red()
            .is_sign_positive()
    );
    assert_eq!(
        SrgbColor::from_rgba8(0, 51, 255, 255),
        SrgbColor::try_new(0.0, 0.2, 1.0, 1.0).expect("in range"),
        "an 8-bit component is divided by 255"
    );
    let snapshot = SystemPreferences::default().with_accent_color(Some(color));
    assert_eq!(snapshot.accent_color(), Some(color));
    assert_eq!(SystemPreferences::default().accent_color(), None);
}

/// Scroll-bar visibility and what a click in the track does are separate
/// observations, each unknown until a host reads it.
fn scroll_bar_observations_stay_apart_and_unknown_until_read() {
    use flui_platform::{ScrollBarPreferences, ScrollBarVisibility, ScrollTrackClick};

    let unknown = ScrollBarPreferences::default();
    assert_eq!(unknown.visibility(), None);
    assert_eq!(unknown.track_click(), None);
    let always = unknown.with_visibility(ScrollBarVisibility::Always);
    assert_eq!(always.visibility(), Some(ScrollBarVisibility::Always));
    assert_eq!(
        always.track_click(),
        None,
        "visibility says nothing of clicks"
    );
    let jumps = unknown.with_track_click(ScrollTrackClick::JumpToSpot);
    assert_eq!(jumps.visibility(), None, "clicks say nothing of visibility");
    assert_eq!(
        SystemPreferences::default()
            .with_scroll_bars(jumps)
            .scroll_bars(),
        &jumps
    );
}

fn wheel_observations_keep_lines_pages_and_characters_apart() {
    use flui_platform::{WheelPreferences, WheelStep};

    let unknown = WheelPreferences::default();
    assert_eq!(unknown.vertical(), None, "an unread axis stays unknown");
    assert_eq!(unknown.horizontal_characters(), None);
    let disabled = WheelPreferences::default()
        .with_vertical(WheelStep::Lines(0))
        .with_horizontal_characters(0);
    assert_eq!(
        disabled.vertical(),
        Some(WheelStep::Lines(0)),
        "zero lines is the system disabling the axis, not an unknown value"
    );
    assert_eq!(disabled.horizontal_characters(), Some(0));
    let paged = WheelPreferences::default()
        .with_vertical(WheelStep::Page)
        .with_horizontal_characters(3);
    assert_eq!(paged.vertical(), Some(WheelStep::Page));
    assert_eq!(
        paged.horizontal_characters(),
        Some(3),
        "a page setting on one axis leaves the other axis's characters"
    );
    assert_ne!(
        WheelPreferences::default().with_vertical(WheelStep::Lines(3)),
        WheelPreferences::default().with_horizontal_characters(3),
        "three lines and three characters are different observations"
    );
    assert_eq!(
        SystemPreferences::default()
            .with_wheel(paged.clone())
            .wheel(),
        &paged,
        "a snapshot carries the wheel observation unchanged"
    );
}

/// Regional formats join a locale as `u` extension keywords (ADR-0278): in
/// key order, inside the extensions in singleton order and before private
/// use, with a key the locale already carries kept as it is. Fails if a key
/// overrides the app's own, lands out of canonical order, or a tag that
/// cannot carry an extension is changed.
fn regional_formats_join_the_locale_a_formatter_takes() {
    use flui_platform::{
        HourCycle, Locale, MeasurementSystem, NumberingSystem, RegionOverride, RegionalFormats,
        Weekday,
    };

    let all = RegionalFormats::default()
        .with_first_weekday(Weekday::Monday)
        .with_hour_cycle(HourCycle::H23)
        .with_measurement(MeasurementSystem::UsCustomary)
        .with_numbering(NumberingSystem::try_new("ARAB").expect("valid numbering"))
        .with_region(RegionOverride::try_new("gb").expect("valid region"));
    let hours = RegionalFormats::default().with_hour_cycle(HourCycle::H23);
    for (tag, formats, expected) in [
        (
            "en-US",
            &all,
            "en-US-u-fw-mon-hc-h23-ms-ussystem-nu-arab-rg-gbzzzz",
        ),
        ("en-US", &RegionalFormats::default(), "en-US"),
        (
            "en-US-u-hc-h12",
            &all,
            "en-US-u-fw-mon-hc-h12-ms-ussystem-nu-arab-rg-gbzzzz",
        ),
        ("ja-JP-u-ca-japanese", &hours, "ja-JP-u-ca-japanese-hc-h23"),
        ("en-a-bbb-x-priv", &hours, "en-a-bbb-u-hc-h23-x-priv"),
        ("de-t-en-z-zzz", &hours, "de-t-en-u-hc-h23-z-zzz"),
        (
            "en-u-attr-co-phonebk",
            &hours,
            "en-u-attr-co-phonebk-hc-h23",
        ),
        ("x-private", &hours, "x-private"),
        ("i-klingon", &hours, "i-klingon"),
    ] {
        let locale: flui_platform::Locale = tag.parse().expect("valid tag");
        assert_eq!(
            formats.apply_to(&locale).to_language_tag(),
            expected
                .parse::<Locale>()
                .expect("valid expectation")
                .to_language_tag(),
            "{tag}"
        );
    }
}

/// Each regional value names itself by its Unicode key's value and is read
/// back from it in any case; a value outside the key's vocabulary is
/// refused. Fails if a variant's name does not read back, or a malformed
/// numbering system or region enters a snapshot.
fn regional_values_read_back_their_unicode_names() {
    use flui_platform::{
        HourCycle, InvalidRegionalFormat, MeasurementSystem, NumberingSystem, RegionOverride,
        Weekday,
    };

    for day in Weekday::ALL {
        assert_eq!(Weekday::from_unicode_value(day.unicode_value()), Some(day));
        let upper = day.unicode_value().to_ascii_uppercase();
        assert_eq!(Weekday::from_unicode_value(&upper), Some(day));
    }
    for cycle in HourCycle::ALL {
        assert_eq!(
            HourCycle::from_unicode_value(cycle.unicode_value()),
            Some(cycle)
        );
    }
    assert!(HourCycle::H23.is_24_hour() && HourCycle::H24.is_24_hour());
    assert!(!HourCycle::H11.is_24_hour() && !HourCycle::H12.is_24_hour());
    for system in MeasurementSystem::ALL {
        assert_eq!(
            MeasurementSystem::from_unicode_value(system.unicode_value()),
            Some(system)
        );
    }
    assert_eq!(Weekday::from_unicode_value("monday"), None);
    assert_eq!(HourCycle::from_unicode_value("h13"), None);
    assert_eq!(MeasurementSystem::from_unicode_value("imperial"), None);

    for bad in ["ar", "latin-ext", "abcdefghi", "la_n"] {
        assert_eq!(
            NumberingSystem::try_new(bad),
            Err(InvalidRegionalFormat::NumberingSystem),
            "{bad}"
        );
    }
    assert_eq!(
        NumberingSystem::try_new("HANIDEC").map(|numbering| numbering.unicode_value().to_owned()),
        Ok("hanidec".to_owned())
    );
    for bad in ["G", "GBR", "4l9", "1234", "g1"] {
        assert_eq!(
            RegionOverride::try_new(bad),
            Err(InvalidRegionalFormat::Region),
            "{bad}"
        );
    }
    let latin_america = RegionOverride::try_new("419").expect("valid region");
    assert_eq!(latin_america.code(), "419");
    assert_eq!(latin_america.unicode_value(), "419zzzz");
    assert_eq!(
        RegionOverride::from_unicode_value("gbzzzz").map(|region| region.code().to_owned()),
        Some("GB".to_owned())
    );
    assert_eq!(
        RegionOverride::from_unicode_value("usca").map(|region| region.code().to_owned()),
        Some("US".to_owned())
    );
    assert_eq!(RegionOverride::from_unicode_value("gb"), None);
}

/// A script the tag names decides, and otherwise the one its language is
/// usually written in, which can depend on the region.
fn a_locale_runs_the_way_its_script_is_written() {
    let runs = |tag: &str| {
        let locale: flui_platform::Locale = tag.parse().expect("a well-formed tag");
        assert_ne!(locale.is_rtl(), locale.is_ltr());
        locale.is_rtl()
    };
    for tag in [
        "ar",
        "fa-IR",
        "he",
        "iw",
        "ps",
        "ur",
        "yi",
        "ji",
        "ug",
        "ckb-IQ",
        "dv",
        "sd",
        "syr",
        "nqo",
        "rhg",
        "pa-Arab",
        "pa_arab",
        "az-Arab",
        "pa-PK",
        "uz-AF",
        "ff-Adlm",
        "ur-Aran",
        "ar-u-nu-latn",
    ] {
        assert!(runs(tag), "{tag}");
    }
    for tag in [
        "en",
        "en-IL",
        "ur-Latn",
        "ur-Latn-PK",
        "sd-Deva",
        "sd-IN",
        "pa",
        "pa-IN",
        "pa-Guru-PK",
        "az",
        "ku",
        "ff",
        "tr",
        "x-ar",
        "zh-Hant",
    ] {
        assert!(!runs(tag), "{tag}");
    }
}

/// Every two- and three-letter language subtag, in lower case.
fn language_subtags() -> impl Iterator<Item = String> {
    let letters = || (b'a'..=b'z').map(char::from);
    let two = letters().flat_map(move |a| letters().map(move |b| format!("{a}{b}")));
    let three = letters().flat_map(move |a| {
        letters().flat_map(move |b| letters().map(move |c| format!("{a}{b}{c}")))
    });
    two.chain(three)
}

/// Every two-letter and three-digit region subtag.
fn region_subtags() -> impl Iterator<Item = String> {
    let letters = || (b'A'..=b'Z').map(char::from);
    let two = letters().flat_map(move |a| letters().map(move |b| format!("{a}{b}")));
    two.chain((0..1000).map(|code| format!("{code:03}")))
}

fn two_tags_have_one_language_through_the_aliases() {
    use flui_platform::Locale;
    let parsed_language = |tag: &str| -> String {
        tag.parse::<Locale>()
            .expect("a language subtag parses")
            .language()
            .to_owned()
    };
    // Every pair with a deprecated code or its replacement on one side.
    let aliased = ["in", "id", "iw", "he", "ji", "yi"];
    for left in aliased {
        for right in language_subtags() {
            assert_eq!(
                Locale::same_language(left, &right),
                parsed_language(left) == parsed_language(&right),
                "{left} and {right}"
            );
            let left_tagged = format!("{left}-Latn-US");
            let right_tagged = format!("{right}-DE");
            assert_eq!(
                Locale::same_language(&left_tagged, &right_tagged),
                Locale::same_language(left, &right),
                "{left_tagged} and {right_tagged}"
            );
        }
    }
    // A sample of the rest: each subtag against its neighbours.
    let all: Vec<String> = language_subtags().step_by(97).collect();
    for window in all.windows(2) {
        let [left, right] = window else {
            unreachable!()
        };
        assert!(Locale::same_language(left, left), "{left}");
        assert_eq!(
            Locale::same_language(left, right),
            parsed_language(left) == parsed_language(right),
            "{left} and {right}"
        );
    }
}

fn a_preferred_tag_is_one_the_parser_gives_back() {
    use flui_platform::Locale;
    let parses_to_itself = |tag: &str| {
        tag.parse::<Locale>()
            .is_ok_and(|locale| locale.to_string() == tag)
    };
    let check = |tag: &str| {
        assert_eq!(
            Locale::is_preferred_tag(tag),
            parses_to_itself(tag) && tag.split('-').count() <= 3,
            "{tag}"
        );
    };
    for language in language_subtags() {
        check(&language);
        check(&format!("{language}-Latn"));
        check(&format!("{language}-Hant-HK"));
    }
    for region in region_subtags() {
        check(&format!("en-{region}"));
        check(&format!("zh-Hant-{region}"));
    }
    // Deprecated codes parse to their replacements, so they are no pack's tag.
    for tag in [
        "iw", "in", "ji", "en-BU", "de-DD", "fr-FX", "pt-TP", "ar-YD", "fr-ZR",
    ] {
        assert!(!Locale::is_preferred_tag(tag), "{tag}");
    }
    // Another case, another separator, a variant and an extension, though
    // `Locale` parses the last two to themselves.
    for tag in [
        "DE",
        "de-at",
        "de_AT",
        "de-latn",
        "de-AT-",
        "-de",
        "de--AT",
        "",
        "de-1996",
        "en-US-u-nu-latn",
        "de-Latn-AT-1996",
        "x-private",
        "i-klingon",
        "deutsch",
    ] {
        assert!(!Locale::is_preferred_tag(tag), "{tag}");
    }
    assert!(parses_to_itself("de-1996") && parses_to_itself("en-US-u-nu-latn"));
}

fn a_declaration_is_read_by_one_parser() {
    use flui_platform::LanguageList;
    for (list, entries) in [
        ("en", Some(&["en"][..])),
        ("en,de", Some(&["en", "de"][..])),
        (
            "zh-Hant-HK,sr-Latn,es-419",
            Some(&["zh-Hant-HK", "sr-Latn", "es-419"][..]),
        ),
        // Deprecated codes are what an older `flui.toml` may say.
        ("iw,in", Some(&["iw", "in"][..])),
        ("DE", None),
        ("de_AT", None),
        ("en, de", None),
        ("en,", None),
        ("", None),
        ("de-1996", None),
        ("en-US-u-nu-latn", None),
    ] {
        let parsed = LanguageList::parse(list);
        assert_eq!(
            parsed.map(|parsed| parsed.locales().count()),
            entries.map(<[&str]>::len),
            "{list}"
        );
        if let (Some(parsed), Some(entries)) = (parsed, entries) {
            for entry in entries {
                assert!(parsed.names(entry), "{list} names {entry}");
            }
        }
    }
    let declared = LanguageList::parse("iw,de-AT").expect("a list");
    assert!(declared.names("he"));
    assert!(declared.names("he-IL"));
    assert!(declared.names("de"));
    assert!(declared.names("de-CH"));
    assert!(!declared.names("en"));
    assert!(!declared.names("dea"));
    let locales: Vec<String> = declared
        .locales()
        .map(|locale| locale.to_string())
        .collect();
    assert_eq!(locales, ["he", "de-AT"]);
    const DECLARED: bool = match LanguageList::parse("en,de") {
        Some(list) => list.names("de-AT"),
        None => false,
    };
    const { assert!(DECLARED) };
}

fn a_locale_gives_its_unicode_keywords() {
    use flui_platform::Locale;
    let locale: Locale = "ar-EG-u-ca-islamic-civil-nu-latn-rg-dezzzz-x-nu-arab"
        .parse()
        .expect("a tag");
    assert_eq!(locale.unicode_keyword("nu"), Some("latn"));
    assert_eq!(locale.unicode_keyword("rg"), Some("dezzzz"));
    assert_eq!(locale.unicode_keyword("ca"), Some("islamic-civil"));
    assert_eq!(locale.unicode_keyword("hc"), None);
    let plain: Locale = "de-CH".parse().expect("a tag");
    assert_eq!(plain.unicode_keyword("nu"), None);
    let private: Locale = "en-x-u-nu-latn".parse().expect("a tag");
    assert_eq!(private.unicode_keyword("nu"), None);
    let other_extension: Locale = "en-t-de-u-nu-thai".parse().expect("a tag");
    assert_eq!(other_extension.unicode_keyword("nu"), Some("thai"));
}

fn the_number_region_is_the_numeric_region_the_override_or_the_first_preferred_locales() {
    use flui_platform::{Locale, RegionOverride, RegionalFormats};
    let region = |code: &str| RegionOverride::try_new(code).expect("a region");
    let list = |tags: &[&str]| -> Vec<Locale> {
        tags.iter().map(|tag| tag.parse().expect("a tag")).collect()
    };
    let none = RegionalFormats::default();
    let overridden = none.with_region(region("DK"));
    let numeric = overridden.with_numeric_region(region("US"));
    type Row<'a> = (
        &'a str,
        &'a RegionalFormats,
        &'a str,
        &'a [&'a str],
        Option<&'a str>,
    );
    let rows: &[Row<'_>] = &[
        (
            "a numeric region over an override",
            &numeric,
            "en",
            &["en-GB"],
            Some("US"),
        ),
        (
            "a numeric region over an empty list",
            &numeric,
            "de",
            &[],
            Some("US"),
        ),
        (
            "an override whatever the list",
            &overridden,
            "en",
            &["en-US"],
            Some("DK"),
        ),
        (
            "an override in another language",
            &overridden,
            "ja",
            &["de-DE"],
            Some("DK"),
        ),
        (
            "the first locale's region for its language",
            &none,
            "de",
            &["de-DE", "en-US"],
            Some("DE"),
        ),
        (
            "the first locale's region for another",
            &none,
            "en",
            &["de-DE", "en-US"],
            Some("DE"),
        ),
        (
            "the first of the language that names one",
            &none,
            "en",
            &["de", "en-IN"],
            Some("IN"),
        ),
        (
            "a deprecated code of the language",
            &none,
            "he",
            &["de", "iw-IL"],
            Some("IL"),
        ),
        (
            "none for a list without a region",
            &none,
            "en",
            &["de", "en"],
            None,
        ),
        ("none for an empty list", &none, "en", &[], None),
    ];
    for (row, formats, language, preferred, expected) in rows {
        let got = formats.number_region(language, &list(preferred));
        assert_eq!(got.as_ref().map(RegionOverride::code), *expected, "{row}");
    }
    let locale: Locale = "en-US".parse().expect("a tag");
    assert_eq!(
        none.with_numeric_region(region("DE")).apply_to(&locale),
        locale,
        "a numeric region is no keyword"
    );
}
#[test]
fn preferences_contract() {
    crate::run_table(
        "preferences_contract",
        &[
            (
                "deprecated_subtags_canonicalize_everywhere_a_locale_is_built",
                deprecated_subtags_canonicalize_everywhere_a_locale_is_built as fn(),
            ),
            (
                "preferred_language_identity_preserves_variants_and_extensions",
                preferred_language_identity_preserves_variants_and_extensions as fn(),
            ),
            (
                "a_locale_runs_the_way_its_script_is_written",
                a_locale_runs_the_way_its_script_is_written as fn(),
            ),
            (
                "malformed_preferred_language_tags_are_refused",
                malformed_preferred_language_tags_are_refused as fn(),
            ),
            (
                "native_mouse_geometry_preserves_full_area_and_half_extents",
                native_mouse_geometry_preserves_full_area_and_half_extents as fn(),
            ),
            (
                "native_gesture_timings_remain_independent",
                native_gesture_timings_remain_independent as fn(),
            ),
            (
                "native_touch_geometry_projects_each_context_and_refuses_overflow",
                native_touch_geometry_projects_each_context_and_refuses_overflow as fn(),
            ),
            (
                "gesture_geometry_refuses_invalid_distances_and_speeds",
                gesture_geometry_refuses_invalid_distances_and_speeds as fn(),
            ),
            (
                "motion_duration_observations_preserve_their_meaning",
                motion_duration_observations_preserve_their_meaning as fn(),
            ),
            (
                "invalid_text_observations_cannot_enter_a_snapshot",
                invalid_text_observations_cannot_enter_a_snapshot as fn(),
            ),
            (
                "wheel_observations_keep_lines_pages_and_characters_apart",
                wheel_observations_keep_lines_pages_and_characters_apart as fn(),
            ),
            (
                "an_accent_colour_enters_only_as_finite_srgb_in_range",
                an_accent_colour_enters_only_as_finite_srgb_in_range as fn(),
            ),
            (
                "scroll_bar_observations_stay_apart_and_unknown_until_read",
                scroll_bar_observations_stay_apart_and_unknown_until_read as fn(),
            ),
            (
                "regional_formats_join_the_locale_a_formatter_takes",
                regional_formats_join_the_locale_a_formatter_takes as fn(),
            ),
            (
                "regional_values_read_back_their_unicode_names",
                regional_values_read_back_their_unicode_names as fn(),
            ),
            (
                "two_tags_have_one_language_through_the_aliases",
                two_tags_have_one_language_through_the_aliases as fn(),
            ),
            (
                "a_preferred_tag_is_one_the_parser_gives_back",
                a_preferred_tag_is_one_the_parser_gives_back as fn(),
            ),
            (
                "a_declaration_is_read_by_one_parser",
                a_declaration_is_read_by_one_parser as fn(),
            ),
            (
                "a_locale_gives_its_unicode_keywords",
                a_locale_gives_its_unicode_keywords as fn(),
            ),
            (
                "the_number_region_is_the_numeric_region_the_override_or_the_first_preferred_locales",
                the_number_region_is_the_numeric_region_the_override_or_the_first_preferred_locales
                    as fn(),
            ),
        ],
    );
}

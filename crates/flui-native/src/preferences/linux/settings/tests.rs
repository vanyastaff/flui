//! What the portal's settings mean: the types a value may have, the setting
//! that answers for another, the backend that wins, and what a portal that
//! lacks a setting leaves of it.

use flui_platform::{Locale, RegionalFormats};
use zbus::Variant;

use super::*;

/// The answer of a portal that lists `entries` in this order.
fn reply<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str, Variant<'a>)>) -> SettingsReply {
    let mut reply = SettingsReply::default();
    for (namespace, key, value) in entries {
        reply.kde |= namespace == KDE;
        // As the reply is read: a key nothing observes is passed over.
        if let Some(setting) = Setting::of(namespace, key) {
            let value = OwnedVariant::try_from(value).expect("an owned value");
            reply.entries.push((setting, value));
        }
    }
    reply
}

/// The snapshot of settings taken from one portal's `entries`.
fn preferences<const N: usize>(entries: [(&str, &str, Variant<'_>); N]) -> SystemPreferences {
    let mut settings = PortalSettings::default();
    assert_eq!(settings.take(reply(entries), Missing::Withdraws), N > 0);
    settings.preferences(&SystemPreferences::default())
}

fn each_setting_is_one_preference() {
    let blue = SrgbColor::try_new(0.21, 0.52, 0.89, 1.0).expect("in range");
    let mut settings = PortalSettings::default();
    assert_eq!(settings.appearance(), Brightness::Light, "no portal yet");
    assert!(settings.take(
        reply([
            (APPEARANCE, "reduced-motion", 1u32.into()),
            (APPEARANCE, "color-scheme", 1u32.into()),
            (APPEARANCE, "contrast", 1u32.into()),
            (APPEARANCE, "accent-color", (0.21, 0.52, 0.89).into()),
            (GNOME, "text-scaling-factor", 1.25.into()),
            (GNOME, "clock-format", "12h".into()),
            (GNOME, "overlay-scrolling", true.into()),
        ]),
        Missing::Withdraws,
    ));
    let read = settings.preferences(&SystemPreferences::default());
    assert_eq!(settings.appearance(), Brightness::Dark);
    assert_eq!(read.motion(), Some(MotionPreference::Reduce));
    assert_eq!(read.high_contrast(), Some(true));
    assert_eq!(read.accent_color(), Some(blue));
    assert_eq!(read.text_scale(), Some(1.25));
    assert_eq!(read.regional().hour_cycle(), Some(HourCycle::H12));
    assert_eq!(
        read.scroll_bars().visibility(),
        Some(ScrollBarVisibility::WhenScrolling)
    );
}

/// The other values a setting has, each beside the preference it is.
fn every_other_value_has_its_meaning() {
    for (value, scheme) in [
        (0u32, Brightness::Light),
        (2, Brightness::Light),
        (42, Brightness::Light),
    ] {
        let mut settings = PortalSettings::default();
        assert!(settings.take(
            reply([(APPEARANCE, "color-scheme", value.into())]),
            Missing::Withdraws
        ));
        assert_eq!(settings.appearance(), scheme, "{value}");
    }
    for value in [0u32, 42] {
        assert_eq!(
            preferences([(APPEARANCE, "reduced-motion", value.into())]).motion(),
            Some(MotionPreference::NoPreference),
            "{value}"
        );
        assert_eq!(
            preferences([(APPEARANCE, "contrast", value.into())]).high_contrast(),
            Some(false),
            "{value}"
        );
    }
    assert_eq!(
        preferences([(GNOME, "overlay-scrolling", false.into())])
            .scroll_bars()
            .visibility(),
        Some(ScrollBarVisibility::Always)
    );
    let subpixel = |order| Some(TextSmoothing::Subpixel { order });
    for (smoothed, stripes, smoothing) in [
        ("none", "rgb", Some(TextSmoothing::Grayscale)),
        ("grayscale", "rgb", Some(TextSmoothing::Grayscale)),
        ("rgba", "rgb", subpixel(Some(SubpixelOrder::Rgb))),
        ("rgba", "bgr", subpixel(Some(SubpixelOrder::Bgr))),
        ("rgba", "vrgb", subpixel(None)),
    ] {
        let read = preferences([
            (GNOME, "font-antialiasing", smoothed.into()),
            (GNOME, "font-rgba-order", stripes.into()),
        ]);
        assert_eq!(read.text_smoothing(), smoothing, "{smoothed}, {stripes}");
    }
    assert_eq!(
        preferences([(GNOME, "font-rgba-order", "rgb".into())]).text_smoothing(),
        None,
        "an order is no wish"
    );
    assert_eq!(preferences([]), SystemPreferences::default());
}

/// GNOME's own settings answer where the portal's are missing, and only there.
fn a_gnome_setting_answers_where_the_portal_has_none() {
    let gnome = |animations: bool, contrast: bool| {
        preferences([
            (GNOME, "enable-animations", animations.into()),
            (GNOME_A11Y, "high-contrast", contrast.into()),
        ])
    };
    assert_eq!(gnome(false, true).motion(), Some(MotionPreference::Reduce));
    assert_eq!(gnome(false, true).high_contrast(), Some(true));
    assert_eq!(
        gnome(true, false).motion(),
        Some(MotionPreference::NoPreference)
    );
    assert_eq!(gnome(true, false).high_contrast(), Some(false));
    let both = preferences([
        (GNOME, "enable-animations", true.into()),
        (GNOME_A11Y, "high-contrast", true.into()),
        (APPEARANCE, "reduced-motion", 1u32.into()),
        (APPEARANCE, "contrast", 0u32.into()),
    ]);
    assert_eq!(both.motion(), Some(MotionPreference::Reduce));
    assert_eq!(both.high_contrast(), Some(false));
}

/// Any accent component outside `0..=1`, NaN included, is the portal's
/// "unset", which clears an accent accepted before.
fn an_accent_out_of_range_is_unset() {
    let green = SrgbColor::try_new(0.0, 1.0, 0.0, 1.0).expect("in range");
    let accent = |settings: &PortalSettings| {
        settings
            .preferences(&SystemPreferences::default())
            .accent_color()
    };
    for unset in [
        (-1.0, -1.0, -1.0),
        (0.5, 1.5, 0.5),
        (f64::NAN, 0.5, 0.5),
        (0.5, 0.5, f64::INFINITY),
    ] {
        let mut settings = PortalSettings::default();
        for (value, expected) in [((0.0, 1.0, 0.0), Some(green)), (unset, None)] {
            assert!(settings.take(
                reply([(APPEARANCE, "accent-color", value.into())]),
                Missing::Keeps
            ));
            assert_eq!(accent(&settings), expected, "{value:?}");
        }
    }
}

/// Two backends that have a setting answer it both, the preferred one first:
/// it wins, as in the portal's own `ReadOne`, and the other gives only what
/// the first lacks.
fn the_first_backend_that_has_a_setting_answers_it() {
    let read = preferences([
        (APPEARANCE, "contrast", 1u32.into()),
        (APPEARANCE, "contrast", 0u32.into()),
        (APPEARANCE, "reduced-motion", 1u32.into()),
    ]);
    assert_eq!(read.high_contrast(), Some(true));
    assert_eq!(read.motion(), Some(MotionPreference::Reduce));
}

/// A value of another type, or outside what a snapshot admits, is refused
/// alone: the setting keeps what it had and the others are taken.
fn a_refused_value_keeps_what_the_setting_had() {
    let mut settings = PortalSettings::default();
    assert!(settings.take(
        reply([
            (GNOME, "text-scaling-factor", 1.5.into()),
            (APPEARANCE, "contrast", 1u32.into()),
            (GNOME, "clock-format", "24h".into()),
        ]),
        Missing::Withdraws
    ));
    for scale in [
        Variant::from(f64::NAN),
        0.0.into(),
        100.0.into(),
        "2".into(),
    ] {
        assert!(settings.take(
            reply([
                (GNOME, "text-scaling-factor", scale),
                (APPEARANCE, "contrast", "high".into()),
                (GNOME, "clock-format", "auto".into()),
                (APPEARANCE, "reduced-motion", 1u32.into()),
            ]),
            Missing::Keeps
        ));
        let read = settings.preferences(&SystemPreferences::default());
        assert_eq!(read.text_scale(), Some(1.5));
        assert_eq!(read.high_contrast(), Some(true));
        assert_eq!(read.regional().hour_cycle(), Some(HourCycle::H23));
        assert_eq!(read.motion(), Some(MotionPreference::Reduce));
    }
}

/// A setting the answer lacks keeps its value while the same portal answers
/// and loses it once another does; an answer with no observed setting is no
/// answer to either. The hour cycle withdrawn is the environment's again.
fn a_missing_setting_is_withdrawn_by_another_portal() {
    let environment = SystemPreferences::default()
        .with_locales([Locale::from_language_tag("fr-CA").expect("a tag")])
        .with_regional(RegionalFormats::default().with_hour_cycle(HourCycle::H23));
    let mut settings = PortalSettings::default();
    assert!(settings.take(
        reply([
            (APPEARANCE, "color-scheme", 1u32.into()),
            (GNOME, "text-scaling-factor", 1.5.into()),
            (GNOME, "clock-format", "12h".into()),
        ]),
        Missing::Withdraws
    ));
    let other = || reply([(APPEARANCE, "contrast", 1u32.into())]);
    assert!(settings.take(other(), Missing::Keeps));
    assert!(!settings.take(reply([]), Missing::Withdraws));
    let kept = settings.preferences(&environment);
    assert_eq!(kept.text_scale(), Some(1.5));
    assert_eq!(kept.regional().hour_cycle(), Some(HourCycle::H12));
    assert_eq!(settings.appearance(), Brightness::Dark);

    assert!(settings.take(other(), Missing::Withdraws));
    let withdrawn = settings.preferences(&environment);
    assert_eq!(withdrawn.text_scale(), None);
    assert_eq!(withdrawn.high_contrast(), Some(true));
    assert_eq!(withdrawn.regional().hour_cycle(), Some(HourCycle::H23));
    assert_eq!(withdrawn.locales(), environment.locales());
    assert_eq!(settings.appearance(), Brightness::Light);
}

/// The time between the two presses of a double click is GNOME's number or
/// Plasma's text, Plasma's where the portal has both, and one that no second
/// press could meet is refused.
fn a_double_click_is_as_long_as_the_desktop_says() {
    let interval = |entries: Vec<(&str, &str, Variant<'_>)>| {
        let mut settings = PortalSettings::default();
        assert!(settings.take(reply(entries), Missing::Withdraws));
        let read = settings.preferences(&SystemPreferences::default());
        read.gestures().double_click_interval()
    };
    let gnome = |millis: i32| (GNOME_MOUSE, "double-click", Variant::from(millis));
    let kde = |written: &'static str| (KDE, "DoubleClickInterval", Variant::from(written));
    let millis = |millis| Some(Duration::from_millis(millis));

    for (entries, expected) in [
        (vec![gnome(400)], millis(400)),
        (vec![kde("650")], millis(650)),
        (vec![gnome(400), kde("650")], millis(650)),
        (vec![kde("650"), gnome(400)], millis(650)),
        (vec![gnome(5_000)], millis(5_000)),
        (vec![gnome(5_001)], None),
        (vec![gnome(i32::MAX)], None),
        (vec![gnome(0)], None),
        (vec![gnome(-1)], None),
        (vec![kde("soon"), gnome(400)], millis(400)),
        (vec![kde("0")], None),
        (vec![(GNOME_MOUSE, "double-click", "400".into())], None),
        (vec![(APPEARANCE, "contrast", 0u32.into())], None),
    ] {
        assert_eq!(interval(entries.clone()), expected, "{entries:?}");
    }

    // What the next answer of the same portal, from Plasma's group or without it, leaves of
    // Plasma's 650 ms over GNOME's 400.
    let theme = || {
        (
            KDE,
            "LookAndFeelPackage",
            Variant::from("org.kde.breeze.desktop"),
        )
    };
    for (next, expected) in [
        (vec![gnome(400), theme()], millis(400)),
        (vec![gnome(400)], millis(650)),
        (vec![gnome(400), theme(), kde("soon")], millis(650)),
        (vec![gnome(400), theme(), kde("300")], millis(300)),
    ] {
        let mut settings = PortalSettings::default();
        assert!(settings.take(reply([gnome(400), kde("650")]), Missing::Withdraws));
        assert!(settings.take(reply(next.clone()), Missing::Keeps));
        let read = settings.preferences(&SystemPreferences::default());
        assert_eq!(
            read.gestures().double_click_interval(),
            expected,
            "{next:?}"
        );
    }
}

#[test]
fn the_portals_settings() {
    crate::table_test::run_table(
        "the_portals_settings",
        &[
            (
                "each_setting_is_one_preference",
                each_setting_is_one_preference as fn(),
            ),
            (
                "every_other_value_has_its_meaning",
                every_other_value_has_its_meaning,
            ),
            (
                "a_gnome_setting_answers_where_the_portal_has_none",
                a_gnome_setting_answers_where_the_portal_has_none,
            ),
            (
                "an_accent_out_of_range_is_unset",
                an_accent_out_of_range_is_unset,
            ),
            (
                "the_first_backend_that_has_a_setting_answers_it",
                the_first_backend_that_has_a_setting_answers_it,
            ),
            (
                "a_refused_value_keeps_what_the_setting_had",
                a_refused_value_keeps_what_the_setting_had,
            ),
            (
                "a_missing_setting_is_withdrawn_by_another_portal",
                a_missing_setting_is_withdrawn_by_another_portal,
            ),
            (
                "a_double_click_is_as_long_as_the_desktop_says",
                a_double_click_is_as_long_as_the_desktop_says,
            ),
        ],
    );
}

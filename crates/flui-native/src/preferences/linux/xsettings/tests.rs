//! What an `_XSETTINGS_SETTINGS` value means. The loop's tests hear a manager of a screen
//! come, change its settings and go.

use super::*;

/// One setting of a value.
enum Setting {
    Integer(&'static str, i32),
    Text(&'static str, &'static str),
    Colour(&'static str),
    Unknown(&'static str),
}

/// The bytes a manager publishes `settings` as.
fn published(settings: &[Setting], big_endian: bool) -> Vec<u8> {
    let card16 = |value: u16| {
        if big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        }
    };
    let card32 = |value: u32| {
        if big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        }
    };
    let text = |bytes: &mut Vec<u8>, text: &str| {
        bytes.extend(text.as_bytes());
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    };
    let mut bytes = vec![u8::from(big_endian), 0, 0, 0];
    bytes.extend(card32(7));
    bytes.extend(card32(u32::try_from(settings.len()).expect("a few")));
    for setting in settings {
        let (kind, name) = match setting {
            Setting::Integer(name, _) => (0, name),
            Setting::Text(name, _) => (1, name),
            Setting::Colour(name) => (2, name),
            Setting::Unknown(name) => (9, name),
        };
        bytes.extend([kind, 0]);
        bytes.extend(card16(u16::try_from(name.len()).expect("short")));
        text(&mut bytes, name);
        bytes.extend(card32(3));
        match setting {
            Setting::Integer(_, value) => {
                bytes.extend(card32(u32::from_ne_bytes(value.to_ne_bytes())));
            }
            Setting::Text(_, value) => {
                bytes.extend(card32(u32::try_from(value.len()).expect("short")));
                text(&mut bytes, value);
            }
            Setting::Colour(_) => bytes.extend([0; 8]),
            Setting::Unknown(_) => {}
        }
    }
    bytes
}

#[test]
fn an_integer_is_found_among_settings_of_every_type() {
    use Setting::{Colour, Integer, Text, Unknown};
    let time = "Net/DoubleClickTime";
    let cases = [
        (vec![Integer(time, 400)], Some(Some(400))),
        (
            vec![
                Text("Net/ThemeName", "Greybird"),
                Colour("Gtk/Accent"),
                Integer(time, 650),
            ],
            Some(Some(650)),
        ),
        (vec![Integer("Net/DoubleClickDistance", 5)], Some(None)),
        (vec![Text(time, "400")], None),
        (vec![Integer(time, -1)], Some(Some(-1))),
        (vec![Unknown("Net/New"), Integer(time, 400)], None),
        (vec![], Some(None)),
    ];
    for big_endian in [false, true] {
        for (index, (settings, expected)) in cases.iter().enumerate() {
            let bytes = published(settings, big_endian);
            assert_eq!(
                integer(&bytes, DOUBLE_CLICK_TIME).ok(),
                *expected,
                "case {index}, big endian: {big_endian}"
            );
        }
    }
}

/// A value a manager cut short, or one of no known byte order, holds nothing
/// past the cut and is no failure.
#[test]
fn a_value_cut_short_holds_no_setting() {
    let whole = published(
        &[
            Setting::Text("Net/ThemeName", "Greybird"),
            Setting::Integer("Net/DoubleClickTime", 400),
        ],
        false,
    );
    for length in 0..whole.len() {
        assert!(
            integer(&whole[..length], DOUBLE_CLICK_TIME).is_err(),
            "{length} bytes"
        );
    }
    assert_eq!(integer(&whole, DOUBLE_CLICK_TIME).ok(), Some(Some(400)));
    assert!(integer(&[&[2], &whole[1..]].concat(), DOUBLE_CLICK_TIME).is_err());
    // A length past the end of the address space.
    let mut long = published(&[Setting::Text("a", "b")], false);
    let length = long.len() - 8;
    long[length..length + 4].fill(0xff);
    assert!(integer(&long, DOUBLE_CLICK_TIME).is_err());
}

//! The icons a phone's system bars draw over a window whose content names none.

#![forbid(unsafe_code)]

use flui_painting::styling::OpaqueColor;
use flui_platform::SystemUiOverlayStyle;

/// The icons that are seen over `ground`, the colour the window's frames clear to.
pub(crate) fn icons_over(ground: OpaqueColor) -> SystemUiOverlayStyle {
    if ground.color().is_dark() {
        SystemUiOverlayStyle::Light
    } else {
        SystemUiOverlayStyle::Dark
    }
}

#[cfg(test)]
mod tests {
    use flui_painting::styling::Color;

    use super::*;

    #[test]
    fn the_icons_stand_out_from_the_ground() {
        let over = |red, green, blue| {
            let ground = OpaqueColor::try_new(Color::rgb(red, green, blue));
            icons_over(ground.expect("an opaque colour"))
        };
        // The surfaces of Material 3's light and dark schemes.
        assert_eq!(over(0xfe, 0xf7, 0xff), SystemUiOverlayStyle::Dark);
        assert_eq!(over(0x14, 0x12, 0x18), SystemUiOverlayStyle::Light);
    }
}

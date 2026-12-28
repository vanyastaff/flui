//! The Linux hosts' input: what the Wayland and X11 hosts share, and one file
//! for each.
//!
//! What both share is the keyboard: XKB's keymap, its state and compose
//! ([`xkb`]), and the tables that turn its keysyms and the kernel's key codes
//! into FLUI's keys; and the pixels of an application's cursor or icon as both
//! window systems take them ([`argb`]). The Wayland host reads its compositor's
//! seats (`wayland`), the X11 host XInput 2 and XKB from the X server (`x11`).

pub(crate) mod presses;
pub mod wayland;
pub mod x11;
pub mod xkb;

pub mod argb {
    //! An application's pixels, a cursor's or an icon's, as both Linux window
    //! systems take them: 32-bit ARGB with premultiplied alpha, a Render picture
    //! of the X server's standard `ARGB32` format and a `wl_shm` `ARGB8888` buffer
    //! alike.

    #![forbid(unsafe_code)]

    /// The straight-alpha pixels `rgba` (four bytes each) as `0xAARRGGBB`
    /// values whose colour is premultiplied by their alpha, rounded to the
    /// nearest.
    pub fn premultiplied(rgba: &[u8]) -> impl Iterator<Item = u32> + '_ {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .map(|&[red, green, blue, alpha]| {
                let premultiply = |channel: u8| (u32::from(channel) * u32::from(alpha) + 127) / 255;
                (u32::from(alpha) << 24)
                    | (premultiply(red) << 16)
                    | (premultiply(green) << 8)
                    | premultiply(blue)
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Each pixel becomes one ARGB value: an opaque one keeps its
        /// colour, a transparent one is black, and a translucent one carries
        /// its colour times its alpha.
        #[test]
        fn a_cursor_image_becomes_premultiplied_argb() {
            let pixels = [
                255, 128, 0, 255, // opaque orange
                255, 255, 255, 0, // transparent white
                200, 100, 50, 128, // translucent
            ];
            assert_eq!(
                premultiplied(&pixels).collect::<Vec<u32>>(),
                vec![0xff_ff_80_00, 0x00_00_00_00, 0x80_64_32_19]
            );
        }
    }
}

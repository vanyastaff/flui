//! The icon a Wayland window gives its compositor (`xdg-toplevel-icon`).
//!
//! The window hands over the picture at each size the compositor asked for,
//! drawn for displays at 100% and at 200%: which display shows its taskbar or
//! switcher is the compositor's to know. A compositor without the protocol
//! shows the icon of the desktop entry the window's `app_id` names, and the
//! capability says so.

#![forbid(unsafe_code)]

use flui_platform::{IconImage, WindowIcon};

/// The sides to give a compositor that asked for none: an icon theme's, up to
/// what a switcher shows, in logical pixels.
const THEME: [u16; 6] = [16, 24, 32, 48, 64, 128];

/// The display scales a picture is drawn for. One between them shows the
/// larger reduced.
const SCALES: [u16; 2] = [1, 2];

/// `icon` at each of the logical `sizes`, with the scale each picture is drawn
/// for. A picture smaller than a size is given once, as it was drawn.
pub(crate) fn pictures(icon: &WindowIcon, sizes: &[u16]) -> Vec<(IconImage, u16)> {
    let sizes = if sizes.is_empty() { &THEME } else { sizes };
    let device = |size: u16, scale: u16| size.saturating_mul(scale);
    let largest = sizes
        .iter()
        .max()
        .map_or(0, |size| device(*size, SCALES[1]));
    let icon = icon.within(largest);
    let mut pictures: Vec<(IconImage, u16)> = Vec::with_capacity(sizes.len() * SCALES.len());
    for size in sizes {
        for scale in SCALES {
            let side = device(*size, scale);
            let image = icon.at_side(side);
            let drawn_for = if image.side() == side { scale } else { 1 };
            let given = pictures
                .iter()
                .any(|(given, scale)| (given.side(), *scale) == (image.side(), drawn_for));
            if !given {
                pictures.push((image, drawn_for));
            }
        }
    }
    pictures
}

#[cfg(all(target_os = "linux", feature = "wayland"))]
pub(crate) use live::show;

#[cfg(all(target_os = "linux", feature = "wayland"))]
mod live {
    use std::fs::File;
    use std::os::fd::AsFd;
    use std::os::unix::fs::FileExt;

    use flui_platform::{PlatformFailure, WindowIcon};
    use wayland_client::protocol::wl_buffer::{self, WlBuffer};
    use wayland_client::protocol::wl_shm;
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
    use wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_v1::{
        self, XdgToplevelIconV1,
    };

    use super::pictures;
    use crate::input::linux::argb;
    use crate::owner::linux::wayland::{ToplevelIcons, WaylandState};

    /// Give `toplevel` the picture of `icon`, or back its desktop entry's with
    /// `None`; the surface's next commit shows it.
    ///
    /// # Errors
    /// [`PlatformFailure::Failed`] when the pixels find no memory to share;
    /// the window keeps the icon it has.
    pub(crate) fn show(
        icons: &ToplevelIcons,
        queue: &QueueHandle<WaylandState>,
        toplevel: &XdgToplevel,
        icon: Option<&WindowIcon>,
    ) -> Result<(), PlatformFailure> {
        let Some(icon) = icon else {
            icons.manager.set_icon(toplevel, None);
            return Ok(());
        };
        let pictures = pictures(icon, &icons.sizes.announced());
        let pixels: Vec<u8> = pictures
            .iter()
            .flat_map(|(image, _)| argb::premultiplied(image.rgba()))
            .flat_map(u32::to_le_bytes)
            .collect();
        let failed = |error: std::io::Error| PlatformFailure::Failed {
            message: format!("no shared memory for the window's icon: {error}"),
        };
        let memory = File::from(
            rustix::fs::memfd_create("flui-window-icon", rustix::fs::MemfdFlags::CLOEXEC)
                .map_err(|error| failed(error.into()))?,
        );
        memory.write_all_at(&pixels, 0).map_err(failed)?;
        // 16 sizes of at most 256 logical pixels at two scales are 22 MiB.
        let size = i32::try_from(pixels.len()).expect("BUG: an icon's pictures fit an i32");
        let pool = icons.shm.create_pool(memory.as_fd(), size, queue, ());
        let shown = icons.manager.create_icon(queue, ());
        let mut offset = 0;
        let buffers: Vec<WlBuffer> = pictures
            .iter()
            .map(|(image, scale)| {
                let side = i32::from(image.side());
                let buffer = pool.create_buffer(
                    offset,
                    side,
                    side,
                    side * 4,
                    wl_shm::Format::Argb8888,
                    queue,
                    IconBuffer,
                );
                offset += side * side * 4;
                shown.add_buffer(&buffer, i32::from(*scale));
                buffer
            })
            .collect();
        icons.manager.set_icon(toplevel, Some(&shown));
        // The toplevel keeps the icon it was given. The buffers go after the
        // icon object: one destroyed before it is the protocol's `no_buffer`
        // error.
        shown.destroy();
        for buffer in buffers {
            buffer.destroy();
        }
        pool.destroy();
        Ok(())
    }

    /// The buffer of one of an icon's pictures.
    struct IconBuffer;

    impl Dispatch<WlBuffer, IconBuffer> for WaylandState {
        fn event(
            _: &mut Self,
            _: &WlBuffer,
            _: wl_buffer::Event,
            _: &IconBuffer,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            // The protocol leaves `release` unused.
        }
    }

    impl Dispatch<XdgToplevelIconV1, ()> for WaylandState {
        fn event(
            _: &mut Self,
            _: &XdgToplevelIconV1,
            _: xdg_toplevel_icon_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            // An icon has no events.
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::{IconImage, WindowIcon};

    use super::pictures;

    /// A picture per size and scale, each once, and an icon smaller than a
    /// size given as drawn, at scale 1.
    #[test]
    fn an_icon_is_given_at_each_size_for_both_scales() {
        let icon = |sides: &[u16]| {
            WindowIcon::try_new(sides.iter().map(|side| {
                IconImage::try_new(*side, vec![255; usize::from(*side).pow(2) * 4])
                    .expect("a square")
            }))
            .expect("sides apart")
        };
        /// The icon's sides, the sizes asked for, and the side and the scale of
        /// each picture given.
        type Case<'a> = (&'a [u16], &'a [u16], &'a [(u16, u16)]);
        let table: [(&str, Case<'_>); 4] = [
            (
                "a large picture",
                (&[1024], &[32, 64], &[(32, 1), (64, 2), (64, 1), (128, 2)]),
            ),
            (
                "no preference",
                (
                    &[1024],
                    &[],
                    &[
                        (16, 1),
                        (32, 2),
                        (24, 1),
                        (48, 2),
                        (32, 1),
                        (64, 2),
                        (48, 1),
                        (96, 2),
                        (64, 1),
                        (128, 2),
                        (128, 1),
                        (256, 2),
                    ],
                ),
            ),
            ("a picture of one size", (&[48], &[48, 64], &[(48, 1)])),
            (
                "a small picture and a larger",
                (&[16, 40], &[16, 32], &[(16, 1), (32, 2), (32, 1), (40, 1)]),
            ),
        ];
        for (case, (sides, sizes, expected)) in table {
            let given: Vec<(u16, u16)> = pictures(&icon(sides), sizes)
                .iter()
                .map(|(image, scale)| (image.side(), *scale))
                .collect();
            assert_eq!(given, expected, "{case}");
        }
    }
}

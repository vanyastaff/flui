//! `xdg_toplevel_icon_manager_v1` and the sizes the compositor shows a
//! window's icon at.

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::{
    self, XdgToplevelIconManagerV1,
};

use super::WaylandState;

/// What gives a toplevel its icon: `xdg_toplevel_icon_manager_v1`, the memory
/// its pixels are shared in, and the sizes the compositor asked for.
#[derive(Clone)]
pub(crate) struct ToplevelIcons {
    /// The global, which makes the icons and sets them.
    pub(crate) manager: XdgToplevelIconManagerV1,
    /// What it announced.
    pub(crate) sizes: IconSizes,
    /// `wl_shm`.
    pub(crate) shm: WlShm,
}

/// The sides the compositor shows icons at, in logical pixels, as its
/// `icon_size` events named them; none before they came, and none of a
/// compositor without a preference. Shared through a lock because
/// `wayland-client` keeps an object's data where any thread may read it.
#[derive(Clone, Debug, Default)]
pub(crate) struct IconSizes(Arc<CrossThreadMutex<Vec<u16>>>);

impl IconSizes {
    /// The sizes kept: a theme has eight, and a compositor naming them
    /// without end is not followed past this.
    const MOST: usize = 16;
    /// The largest side kept, the largest an icon theme has.
    const LARGEST: i32 = 256;

    /// The sides announced so far, in the order they came.
    pub(crate) fn announced(&self) -> Vec<u16> {
        self.0.lock().clone()
    }

    /// Keep `side` if it is one an icon can have.
    fn announce(&self, side: i32) {
        let Some(side) = Some(side)
            .filter(|side| (1..=Self::LARGEST).contains(side))
            .and_then(|side| u16::try_from(side).ok())
        else {
            return;
        };
        let mut sizes = self.0.lock();
        if sizes.len() < Self::MOST && !sizes.contains(&side) {
            sizes.push(side);
        }
    }
}

impl Dispatch<XdgToplevelIconManagerV1, IconSizes> for WaylandState {
    fn event(
        _: &mut Self,
        _: &XdgToplevelIconManagerV1,
        event: xdg_toplevel_icon_manager_v1::Event,
        sizes: &IconSizes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Sent right after the bind and never again; `done` ends them.
        if let xdg_toplevel_icon_manager_v1::Event::IconSize { size } = event {
            sizes.announce(size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::IconSizes;

    /// Each side is kept once, a side no icon has is not, and sizes without
    /// end stop at the bound.
    #[test]
    fn the_sizes_kept_are_ones_an_icon_can_have() {
        let sizes = IconSizes::default();
        for side in [48, 0, -16, 48, 257, i32::MAX, 256, 16] {
            sizes.announce(side);
        }
        assert_eq!(sizes.announced(), [48, 256, 16]);
        for side in 60..200 {
            sizes.announce(side);
        }
        assert_eq!(sizes.announced().len(), IconSizes::MOST);
    }
}

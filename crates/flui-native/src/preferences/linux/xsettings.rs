//! The settings a desktop publishes on an X screen (XSETTINGS): the settings
//! manager owns the screen's `_XSETTINGS_S<n>` selection with a window whose
//! `_XSETTINGS_SETTINGS` property holds them all.
//!
//! Xfce, MATE and Cinnamon keep their settings outside what the Settings portal
//! reads, where a portal may still answer with GNOME's default, so what the
//! manager of the screen names holds over the portal. GNOME's own publishes
//! the setting the portal gives.
//!
//! The specification: <https://specifications.freedesktop.org/xsettings/latest/>.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use x11rb::errors::ReplyError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, EventMask, Window};

use crate::owner::linux::double_click_of;
use crate::owner::linux::x11::{LoopSettings, PeerHeard, PeerInterest, PeerWindows};

/// `_XSETTINGS_SETTINGS` is read this far (in 4-byte units): 256 KiB.
const MAX_SETTINGS_UNITS: u32 = 64 * 1024;

/// The double-click interval, in milliseconds.
const DOUBLE_CLICK_TIME: &[u8] = b"Net/DoubleClickTime";

x11rb::atom_manager! {
    /// The names a settings manager is found by.
    Atoms:

    /// The replies the names wait for.
    AtomsCookie {
        MANAGER,
        _XSETTINGS_SETTINGS,
    }
}

/// The settings manager of the platform's screen and what FLUI reads of its
/// settings, on the owner thread.
pub(crate) struct ScreenSettings {
    peers: Rc<PeerWindows>,
    /// `None` on a server that refused the names: nothing is read.
    names: Option<(Atoms, u32)>,
    /// The manager's window; none while no manager runs.
    manager: Cell<Option<Window>>,
    double_click: Cell<Option<Duration>>,
}

impl ScreenSettings {
    /// The settings of the screen `peers` is connected to, read now and again
    /// as its manager says. A server that refuses is one with no manager.
    pub(crate) fn watch(peers: &Rc<PeerWindows>) -> Rc<Self> {
        let xcb = peers.connection().xcb();
        let selection = format!("_XSETTINGS_S{}", peers.connection().screen_number());
        let names = || -> Result<(Atoms, u32), ReplyError> {
            let atoms = Atoms::new(xcb)?;
            let selection = xcb.intern_atom(false, selection.as_bytes())?;
            Ok((atoms.reply()?, selection.reply()?.atom))
        };
        let settings = Self {
            peers: Rc::clone(peers),
            names: names()
                .inspect_err(|error| tracing::debug!(%error, "the X settings are not read"))
                .ok(),
            manager: Cell::new(None),
            double_click: Cell::new(None),
        };
        settings.find_manager();
        Rc::new(settings)
    }

    /// Hear the window that owns the selection now, and read what it holds.
    fn find_manager(&self) {
        let Some((_, selection)) = self.names else {
            return;
        };
        let xcb = self.peers.connection().xcb();
        let owner = xcb
            .get_selection_owner(selection)
            .map_err(ReplyError::from)
            .and_then(x11rb::cookie::Cookie::reply);
        let owner = owner.map_or(x11rb::NONE, |reply| reply.owner);
        let manager = (owner != x11rb::NONE).then_some(owner);
        let before = self.manager.replace(manager);
        if let Some(before) = before.filter(|before| Some(*before) != manager) {
            // Its window may be gone already, which is the answer's error to tell.
            let _ = self
                .peers
                .forget_peer(before, PeerInterest::SettingsManager);
        }
        // Heard before the read: a change between the two is heard after it.
        if let Some(manager) = manager {
            let mask = EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY;
            match self
                .peers
                .hear_peer(manager, PeerInterest::SettingsManager, mask)
            {
                PeerHeard::Heard => {}
                PeerHeard::Gone => self.manager.set(None),
                refused => {
                    tracing::debug!(?refused, "the X settings' changes go unheard");
                }
            }
        }
        self.read();
    }

    /// Read the manager's settings; without a manager there are none.
    fn read(&self) {
        let read = self
            .manager
            .get()
            .zip(self.names)
            .and_then(|(manager, (atoms, _))| {
                let settings = atoms._XSETTINGS_SETTINGS;
                let xcb = self.peers.connection().xcb();
                xcb.get_property(
                    false,
                    manager,
                    settings,
                    AtomEnum::ANY,
                    0,
                    MAX_SETTINGS_UNITS,
                )
                .ok()?
                .reply()
                .inspect_err(|error| tracing::debug!(%error, "the X settings cannot be read"))
                .ok()
            })
            .and_then(|reply| integer(&reply.value, DOUBLE_CLICK_TIME));
        let interval = read.and_then(double_click_of);
        if read.is_some() && interval.is_none() {
            tracing::warn!(?read, "the double-click time of the X settings is refused");
        }
        self.double_click.set(interval);
    }
}

impl LoopSettings for ScreenSettings {
    fn event(&self, event: &Event) -> bool {
        let Some((atoms, selection)) = self.names else {
            return false;
        };
        let before = self.double_click.get();
        let manager = self.manager.get();
        match event {
            Event::ClientMessage(message)
                if message.type_ == atoms.MANAGER
                    && message.window == self.peers.connection().root()
                    && message.data.as_data32()[1] == selection =>
            {
                self.find_manager();
            }
            // Another manager may have the selection by now.
            Event::DestroyNotify(destroyed) if Some(destroyed.window) == manager => {
                self.find_manager();
            }
            Event::PropertyNotify(changed)
                if Some(changed.window) == manager && changed.atom == atoms._XSETTINGS_SETTINGS =>
            {
                self.read();
            }
            _ => return false,
        }
        self.double_click.get() != before
    }

    fn double_click_interval(&self) -> Option<Duration> {
        self.double_click.get()
    }
}

/// The integer setting `name` of `settings`, an `_XSETTINGS_SETTINGS` value.
/// One cut short or of a type nobody knows is read up to there.
fn integer(settings: &[u8], name: &[u8]) -> Option<i32> {
    let mut fields = Fields::of(settings)?;
    // The serial of the whole.
    fields.card32()?;
    let count = fields.card32()?;
    for _ in 0..count {
        let [kind, _] = fields.take()?;
        let length = fields.card16()?;
        let is_it = fields.padded(length.into())? == name;
        // The serial the setting last changed at.
        fields.card32()?;
        match kind {
            0 => {
                let value = i32::from_ne_bytes(fields.card32()?.to_ne_bytes());
                if is_it {
                    return Some(value);
                }
            }
            1 => {
                let length = fields.card32()?;
                fields.padded(usize::try_from(length).ok()?)?;
            }
            // A colour: four 16-bit channels.
            2 => {
                fields.take::<8>()?;
            }
            _ => return None,
        }
    }
    None
}

/// The fields of an `_XSETTINGS_SETTINGS` value, in the byte order it names.
struct Fields<'a> {
    rest: &'a [u8],
    big_endian: bool,
}

impl<'a> Fields<'a> {
    /// The fields after the byte order and its padding.
    fn of(settings: &'a [u8]) -> Option<Self> {
        let ([order, _, _, _], rest) = settings.split_first_chunk()?;
        let big_endian = match order {
            0 => false,
            1 => true,
            _ => return None,
        };
        Some(Self { rest, big_endian })
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (field, rest) = self.rest.split_first_chunk()?;
        self.rest = rest;
        Some(*field)
    }

    fn card16(&mut self) -> Option<u16> {
        let field = self.take()?;
        Some(if self.big_endian {
            u16::from_be_bytes(field)
        } else {
            u16::from_le_bytes(field)
        })
    }

    fn card32(&mut self) -> Option<u32> {
        let field = self.take()?;
        Some(if self.big_endian {
            u32::from_be_bytes(field)
        } else {
            u32::from_le_bytes(field)
        })
    }

    /// `length` bytes, and past them what fills their last four.
    fn padded(&mut self, length: usize) -> Option<&'a [u8]> {
        let (field, _) = self.rest.split_at_checked(length)?;
        self.rest = self.rest.get(length.checked_next_multiple_of(4)?..)?;
        Some(field)
    }
}

#[cfg(test)]
mod tests;

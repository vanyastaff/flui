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

/// What an event left to read again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stale {
    Nothing,
    /// The settings of the manager that is heard.
    Settings,
    /// Who the manager is, and so its settings.
    Manager,
}

/// The settings manager of the platform's screen and what FLUI reads of its
/// settings, on the owner thread.
pub(crate) struct ScreenSettings {
    peers: Rc<PeerWindows>,
    /// `None` on a server that refused the names: nothing is read.
    names: Option<(Atoms, u32)>,
    stale: Cell<Stale>,
    /// The manager's window; none while no manager runs, or one whose changes
    /// and end the server lets nobody hear.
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
            stale: Cell::new(Stale::Manager),
            manager: Cell::new(None),
            double_click: Cell::new(None),
        };
        settings.settle(&|| {});
        Rc::new(settings)
    }

    /// Hear the window that owns the selection now, whose settings are to be
    /// read: what another manager named is dropped.
    fn find_manager(&self, selection: u32) -> Result<(), PeerHeard> {
        let xcb = self.peers.connection().xcb();
        let owner = xcb
            .get_selection_owner(selection)
            .map_err(ReplyError::from)
            .and_then(x11rb::cookie::Cookie::reply);
        let owner = owner.map_or(x11rb::NONE, |reply| reply.owner);
        let found = (owner != x11rb::NONE).then_some(owner);
        let before = self.manager.take();
        self.double_click.set(None);
        if let Some(before) = before.filter(|before| Some(*before) != found) {
            // Its window may be gone already, which is the answer's error to tell.
            let _ = self
                .peers
                .forget_peer(before, PeerInterest::SettingsManager);
        }
        let Some(found) = found else {
            return Ok(());
        };
        let mask = EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY;
        match self
            .peers
            .hear_peer(found, PeerInterest::SettingsManager, mask)
        {
            PeerHeard::Heard => {
                self.manager.set(Some(found));
                Ok(())
            }
            // Its successor announces itself.
            PeerHeard::Gone => Ok(()),
            refused => Err(refused),
        }
    }

    /// The double-click interval the manager's settings name now; none where
    /// they name none, or no manager runs.
    fn read(&self, settings: u32) -> Result<Option<Duration>, LeaveReason> {
        let Some(manager) = self.manager.get() else {
            return Ok(None);
        };
        let xcb = self.peers.connection().xcb();
        let reply = xcb
            .get_property(
                false,
                manager,
                settings,
                AtomEnum::ANY,
                0,
                MAX_SETTINGS_UNITS,
            )
            .map_err(ReplyError::from)
            .and_then(x11rb::cookie::Cookie::reply)
            .map_err(LeaveReason::Unread)?;
        // It has published nothing yet.
        if reply.value.is_empty() {
            return Ok(None);
        }
        match integer(&reply.value, DOUBLE_CLICK_TIME)? {
            Some(millis) => {
                (double_click_of(millis).map(Some)).ok_or(LeaveReason::Interval(millis))
            }
            None => Ok(None),
        }
    }
}

/// Why the settings leave the interval they named before.
#[derive(Debug, thiserror::Error)]
enum LeaveReason {
    #[error("the manager's settings cannot be read: {0}")]
    Unread(ReplyError),
    #[error("the manager's settings are cut short or hold a type nobody knows")]
    Malformed,
    #[error("no interval lasts {0} ms")]
    Interval(i32),
}

impl LoopSettings for ScreenSettings {
    fn event(&self, event: &Event) {
        let Some((atoms, selection)) = self.names else {
            return;
        };
        let manager = self.manager.get();
        let stale = match event {
            Event::ClientMessage(message)
                if message.type_ == atoms.MANAGER
                    && message.window == self.peers.connection().root()
                    && message.data.as_data32()[1] == selection =>
            {
                Stale::Manager
            }
            // Another manager may have the selection by now.
            Event::DestroyNotify(destroyed) if Some(destroyed.window) == manager => Stale::Manager,
            Event::PropertyNotify(changed)
                if Some(changed.window) == manager && changed.atom == atoms._XSETTINGS_SETTINGS =>
            {
                Stale::Settings
            }
            _ => return,
        };
        self.stale.set(self.stale.get().max(stale));
    }

    fn settle(&self, changed: &dyn Fn()) {
        let stale = self.stale.replace(Stale::Nothing);
        let Some((atoms, selection)) = self.names.filter(|_| stale != Stale::Nothing) else {
            return;
        };
        let before = self.double_click.get();
        // Heard before the read: a change between the two is heard after it.
        let heard = if stale == Stale::Manager {
            self.find_manager(selection)
        } else {
            Ok(())
        };
        let read = self.read(atoms._XSETTINGS_SETTINGS);
        if let Ok(interval) = read {
            self.double_click.set(interval);
        }
        if self.double_click.get() != before {
            changed();
        }
        // Told last: a subscriber is the application's code.
        if let Err(refused) = heard {
            tracing::debug!(?refused, "the X settings go unheard, so they are not read");
        }
        if let Err(leave_reason) = read {
            tracing::warn!(%leave_reason, "the X settings are refused");
        }
    }

    fn double_click_interval(&self) -> Option<Duration> {
        self.double_click.get()
    }
}

/// The integer setting `name` of `settings`, an `_XSETTINGS_SETTINGS` value;
/// `None` where it is whole and has none.
///
/// # Errors
///
/// [`LeaveReason::Malformed`] when the value is cut short before the setting, holds
/// a type nobody knows, or has the setting as another type.
fn integer(settings: &[u8], name: &[u8]) -> Result<Option<i32>, LeaveReason> {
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
                    return Ok(Some(value));
                }
            }
            _ if is_it => return Err(LeaveReason::Malformed),
            1 => {
                let length = fields.card32()?;
                fields.padded(usize::try_from(length).map_err(|_| LeaveReason::Malformed)?)?;
            }
            // A colour: four 16-bit channels.
            2 => {
                fields.take::<8>()?;
            }
            _ => return Err(LeaveReason::Malformed),
        }
    }
    Ok(None)
}

/// The fields of an `_XSETTINGS_SETTINGS` value, in the byte order it names. Each fails with
/// [`LeaveReason::Malformed`] past the value's end.
struct Fields<'a> {
    rest: &'a [u8],
    big_endian: bool,
}

impl<'a> Fields<'a> {
    /// The fields after the byte order and its padding.
    fn of(settings: &'a [u8]) -> Result<Self, LeaveReason> {
        match settings.split_first_chunk() {
            Some(([order @ (0 | 1), _, _, _], rest)) => Ok(Self {
                rest,
                big_endian: *order == 1,
            }),
            _ => Err(LeaveReason::Malformed),
        }
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], LeaveReason> {
        let (field, rest) = self
            .rest
            .split_first_chunk()
            .ok_or(LeaveReason::Malformed)?;
        self.rest = rest;
        Ok(*field)
    }

    fn card16(&mut self) -> Result<u16, LeaveReason> {
        let field = self.take()?;
        Ok(if self.big_endian {
            u16::from_be_bytes(field)
        } else {
            u16::from_le_bytes(field)
        })
    }

    fn card32(&mut self) -> Result<u32, LeaveReason> {
        let field = self.take()?;
        Ok(if self.big_endian {
            u32::from_be_bytes(field)
        } else {
            u32::from_le_bytes(field)
        })
    }

    /// `length` bytes, and past them what fills their last four.
    fn padded(&mut self, length: usize) -> Result<&'a [u8], LeaveReason> {
        let field = self.rest.get(..length);
        let rest = (length.checked_next_multiple_of(4)).and_then(|end| self.rest.get(end..));
        let (field, rest) = field.zip(rest).ok_or(LeaveReason::Malformed)?;
        self.rest = rest;
        Ok(field)
    }
}

#[cfg(test)]
mod tests;

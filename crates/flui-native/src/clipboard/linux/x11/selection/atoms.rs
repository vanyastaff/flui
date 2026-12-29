//! The atoms the clipboard thread speaks.

use std::mem::ManuallyDrop;

use x11rb::connection::SequenceNumber;
use x11rb::cookie::Cookie;
use x11rb::errors::{ConnectionError, ReplyOrIdError};
use x11rb::protocol::xproto::{self, ConnectionExt as _, InternAtomReply};

use super::super::connection::{Connection, due_reply};
use crate::clipboard::text::{CONCEALED_HINT, TextForm};

/// The atoms both selections speak.
pub(super) struct Atoms {
    pub(super) targets: xproto::Atom,
    pub(super) timestamp: xproto::Atom,
    /// Several targets in one request (ICCCM §2.6.2).
    pub(super) multiple: xproto::Atom,
    /// The type of the property a `MULTIPLE` names.
    pub(super) atom_pair: xproto::Atom,
    pub(super) incr: xproto::Atom,
    pub(super) text: xproto::Atom,
    /// The hint offered with a concealed write's text.
    pub(super) concealed_hint: xproto::Atom,
    /// `CLIPBOARD_MANAGER` selection for exit handoff.
    pub(super) clipboard_manager: xproto::Atom,
    /// `SAVE_TARGETS` target for exit handoff to a clipboard manager.
    pub(super) save_targets: xproto::Atom,
    /// The type of the empty property a target with no answer has.
    pub(super) null: xproto::Atom,
    /// Each of [`TextForm::OFFERED`], by its position there.
    pub(super) forms: [xproto::Atom; 4],
    /// The thread's window's properties marks replace, in turn (the
    /// `marks` module).
    pub(super) marks: [xproto::Atom; 2],
}

impl Atoms {
    pub(super) fn intern(connection: &Connection) -> Result<Self, ReplyOrIdError> {
        let [
            targets,
            timestamp,
            multiple,
            atom_pair,
            incr,
            text,
            concealed_hint,
            clipboard_manager,
            save_targets,
            null,
            first,
            second,
        ] = intern(
            connection,
            [
                b"TARGETS",
                b"TIMESTAMP",
                b"MULTIPLE",
                b"ATOM_PAIR",
                b"INCR",
                b"TEXT",
                CONCEALED_HINT.as_bytes(),
                b"CLIPBOARD_MANAGER",
                b"SAVE_TARGETS",
                b"NULL",
                b"FLUI_SELECTION_MARK_0",
                b"FLUI_SELECTION_MARK_1",
            ],
        )?;
        let forms = intern(
            connection,
            TextForm::OFFERED.map(|form| form.name().as_bytes()),
        )?;
        Ok(Self {
            targets,
            timestamp,
            multiple,
            atom_pair,
            incr,
            text,
            concealed_hint,
            clipboard_manager,
            save_targets,
            null,
            forms,
            marks: [first, second],
        })
    }

    pub(super) fn form(&self, form: TextForm) -> xproto::Atom {
        let at = TextForm::OFFERED
            .iter()
            .position(|offered| *offered == form)
            .expect("BUG: every form is offered");
        self.forms[at]
    }

    /// The form a target names; `TEXT` is answered as UTF-8.
    pub(super) fn form_of(&self, target: xproto::Atom) -> Option<TextForm> {
        if target == self.text {
            return Some(TextForm::Utf8String);
        }
        let at = self.forms.iter().position(|atom| *atom == target)?;
        Some(TextForm::OFFERED[at])
    }
}

/// Intern `names`, every request sent before the first reply is read.
pub(super) fn intern<const N: usize>(
    connection: &Connection,
    names: [&[u8]; N],
) -> Result<[xproto::Atom; N], ReplyOrIdError> {
    let cookies = names
        .map(|name| connection.intern_atom(false, name))
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let atoms = cookies
        .into_iter()
        .map(|cookie| Ok(cookie.reply()?.atom))
        .collect::<Result<Vec<xproto::Atom>, ReplyOrIdError>>()?;
    Ok(<[xproto::Atom; N]>::try_from(atoms)
        .unwrap_or_else(|_| unreachable!("BUG: one atom is interned for each name")))
}

/// The longest name an atom has: `InternAtom` counts its bytes in 16 bits.
pub(super) const MAX_NAME: usize = u16::MAX as usize;

/// Atoms asked for by name, their replies not waited for.
///
/// The server carries a client's requests out in order, so once it reports
/// the change of a property asked for behind the names, their replies have
/// come before the report: a write and a read each take a timestamp that way
/// and read the names of their formats with it, at no round trip more.
#[derive(Debug, Default)]
pub(super) struct Names(Vec<SequenceNumber>);

impl Names {
    /// Ask for the atoms of `names`, each at most [`MAX_NAME`] bytes.
    pub(super) fn ask<'a>(
        connection: &Connection,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, ConnectionError> {
        let asked = names.into_iter().map(|name| {
            let cookie = connection.intern_atom(false, name.as_bytes())?;
            // A cookie dropped gives its reply up.
            Ok(ManuallyDrop::new(cookie).sequence_number())
        });
        Ok(Self(asked.collect::<Result<Vec<_>, ConnectionError>>()?))
    }

    /// The atoms, in the order asked, once the report of a property changed
    /// behind them came. `None` when one is late after all: another client can
    /// change the thread's properties too, and hold the server after it.
    pub(super) fn answered(
        self,
        connection: &Connection,
    ) -> Result<Option<Vec<xproto::Atom>>, ReplyOrIdError> {
        let mut atoms = Vec::with_capacity(self.0.len());
        let mut asked = self.0.into_iter();
        while let Some(next) = asked.next() {
            let cookie = Cookie::<'_, _, InternAtomReply>::new(connection, next);
            let Some(reply) = due_reply(connection, cookie)? else {
                Self(asked.collect()).discard(connection);
                return Ok(None);
            };
            atoms.push(reply.atom);
        }
        Ok(Some(atoms))
    }

    /// Give the replies up: nothing needs the names any more.
    pub(super) fn discard(self, connection: &Connection) {
        for asked in self.0 {
            Cookie::<'_, _, InternAtomReply>::new(connection, asked).discard_reply_and_errors();
        }
    }
}

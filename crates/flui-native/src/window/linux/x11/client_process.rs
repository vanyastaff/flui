//! What an X11 window says of its process, for a window manager that finds
//! the window no longer answering its pings (`_NET_WM_PING`) and offers to
//! end the process.
//!
//! The process is the one `_NET_WM_PID` names, which the window manager may
//! end only on the machine `WM_CLIENT_MACHINE` names: EWMH requires the
//! machine wherever the process is written. [`ClientMachine`] is that name as
//! the property carries it (ICCCM §4.1.2.9); [`ClientProcess`] keeps the id
//! only beside a machine and only where the window manager's id for the
//! process is the same one, outside every PID namespace a sandbox or
//! container made.

#![forbid(unsafe_code)]

/// How a [`ClientMachine`]'s name is encoded, which names the type of the
/// property it is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameEncoding {
    /// ASCII, written as `STRING` (Latin-1, of which ASCII is the lower half).
    Latin1,
    /// Other UTF-8, written as `UTF8_STRING`, which `STRING` cannot carry.
    Utf8,
}

/// The name of the machine a window's process runs on, as
/// `WM_CLIENT_MACHINE` carries it (ICCCM §4.1.2.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClientMachine {
    name: Box<[u8]>,
    encoding: NameEncoding,
}

impl ClientMachine {
    /// The machine named `name`, the node name `uname` reports. `None` for an
    /// empty name, or one with a control character, a space or bytes that are
    /// not UTF-8: no window manager could match it against a machine, and a
    /// window then writes no `_NET_WM_PID` either ([`ClientProcess`]).
    pub(crate) fn from_node_name(name: &[u8]) -> Option<Self> {
        let encoding = if name.iter().all(u8::is_ascii_graphic) {
            NameEncoding::Latin1
        } else {
            let text = std::str::from_utf8(name).ok()?;
            if text
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
            {
                return None;
            }
            NameEncoding::Utf8
        };
        (!name.is_empty()).then(|| Self {
            name: name.into(),
            encoding,
        })
    }

    /// The name's bytes.
    pub(crate) fn name(&self) -> &[u8] {
        &self.name
    }

    /// How the name is encoded.
    pub(crate) const fn encoding(&self) -> NameEncoding {
        self.encoding
    }
}

/// The inode of the initial PID namespace (`PROC_PID_INIT_INO`, Linux 3.8),
/// which `/proc/self/ns/pid` names for a process outside every PID namespace
/// a sandbox or container made.
const INITIAL_PID_NAMESPACE: u64 = 0xEFFF_FFFC;

/// What a window says of its process: the machine it runs on, and its id,
/// where a window manager on that machine can signal it by that id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClientProcess {
    machine: Option<ClientMachine>,
    id: Option<std::num::NonZeroU32>,
}

impl ClientProcess {
    /// The process `id`, on the machine `node_name` names (what `uname`
    /// reports), in the PID namespace `/proc/self/ns/pid` names (its link,
    /// `pid:[<inode>]`; `None` where it cannot be read).
    ///
    /// The id is kept only beside a machine (EWMH) and only in the initial PID
    /// namespace: a window manager kills a window that stopped answering its
    /// pings by this id, and inside a sandbox's or container's namespace
    /// (Flatpak, a container, a WSL distribution) the id names another
    /// process outside it. The `NSpid` line of `/proc/self/status` cannot
    /// tell: a sandbox that mounts its own `/proc`, as Flatpak's does, lists
    /// one id there. A namespace that cannot be read keeps no id either, and
    /// a window manager inside the same namespace loses only its offer to end
    /// the process.
    pub(crate) fn read(node_name: &[u8], namespace: Option<&str>, id: u32) -> Self {
        let machine = ClientMachine::from_node_name(node_name);
        let initial = namespace.and_then(namespace_inode) == Some(INITIAL_PID_NAMESPACE);
        let id = machine
            .as_ref()
            .filter(|_| initial)
            .and_then(|_| std::num::NonZeroU32::new(id));
        Self { machine, id }
    }

    /// The machine a window names in `WM_CLIENT_MACHINE`.
    pub(crate) const fn machine(&self) -> Option<&ClientMachine> {
        self.machine.as_ref()
    }

    /// The id a window names in `_NET_WM_PID`, only beside its machine.
    pub(crate) const fn id(&self) -> Option<std::num::NonZeroU32> {
        self.id
    }
}

/// The inode a namespace link (`pid:[4026531836]`) names.
fn namespace_inode(link: &str) -> Option<u64> {
    link.strip_prefix("pid:[")?
        .strip_suffix(']')?
        .parse::<u64>()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node name is written as the text type that carries it, and a name no
    /// window manager could match against a machine is not written.
    #[test]
    fn a_machine_name_is_written_in_the_type_that_carries_it() {
        // (case, the node name, its encoding)
        let table: &[(&str, &[u8], Option<NameEncoding>)] = &[
            (
                "a host",
                b"build-07.example.org",
                Some(NameEncoding::Latin1),
            ),
            ("UTF-8", "h\u{f6}st".as_bytes(), Some(NameEncoding::Utf8)),
            ("empty", b"", None),
            ("a space", b"my host", None),
            ("a control character", b"host\n", None),
            ("not UTF-8", b"h\xF6st", None),
        ];
        for (case, name, encoding) in table {
            let machine = ClientMachine::from_node_name(name);
            assert_eq!(
                machine.as_ref().map(ClientMachine::encoding),
                *encoding,
                "{case}"
            );
            if let Some(machine) = machine {
                assert_eq!(machine.name(), *name, "{case}: the bytes");
            }
        }
    }

    /// A process id is written only beside a machine and only from the
    /// initial PID namespace, where a window manager's id for the process is
    /// the same one; anywhere else, or where the namespace cannot be read, the
    /// machine alone is.
    #[test]
    fn a_process_id_is_written_only_where_a_window_manager_can_use_it() {
        const INITIAL: &str = "pid:[4026531836]";
        // (case, node name, the namespace link, the machine written, the id
        //  written)
        type Case = (
            &'static str,
            &'static [u8],
            Option<&'static str>,
            bool,
            Option<u32>,
        );
        let table: &[Case] = &[
            (
                "the initial namespace",
                b"host",
                Some(INITIAL),
                true,
                Some(4242),
            ),
            (
                "a sandbox's namespace",
                b"host",
                Some("pid:[4026532223]"),
                true,
                None,
            ),
            ("an unreadable namespace", b"host", None, true, None),
            (
                "a link of another kind",
                b"host",
                Some("net:[4026531836]"),
                true,
                None,
            ),
            ("a malformed link", b"host", Some("pid:[x]"), true, None),
            ("no machine", b"", Some(INITIAL), false, None),
        ];
        for (case, name, namespace, machine, id) in table {
            let process = ClientProcess::read(name, *namespace, 4242);
            assert_eq!(process.machine().is_some(), *machine, "{case}: the machine");
            assert_eq!(
                process.id().map(std::num::NonZeroU32::get),
                *id,
                "{case}: the id"
            );
        }
    }
}

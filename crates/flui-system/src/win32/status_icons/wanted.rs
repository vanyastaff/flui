//! The icons the application wants, between its thread and the icons' own.

use std::collections::BTreeMap;

use flui_foundation::sync::CrossThreadMutex;

use crate::status_icon::{StatusDrawing, StatusError, StatusFeed, StatusIconId};

/// An icon among those of the process, as the shell numbers it.
///
/// The shell keeps where the user put an icon, and whether it hides, by the
/// executable and this number, so it comes from the icon's name and is the same in
/// each run. 16 bits: what the shell tells of an icon carries no more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct IconNumber(u16);

impl IconNumber {
    /// The number `raw` of a message.
    pub(super) fn from_shell(raw: u16) -> Self {
        Self(raw)
    }

    pub(super) fn get(self) -> u16 {
        self.0
    }

    /// The number the name `id` asks for: FNV-1a, folded.
    fn preferred(id: &StatusIconId) -> Self {
        let hash = (id.as_str().bytes()).fold(0x811C_9DC5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        let [a, b, c, d] = hash.to_le_bytes();
        Self(u16::from_le_bytes([a ^ c, b ^ d]))
    }

    fn after(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// One icon the application wants.
#[derive(Clone)]
pub(super) struct WantedIcon {
    /// Which picture of which icon this is: never the same twice.
    pub(super) revision: u64,
    pub(super) drawing: StatusDrawing,
    pub(super) feed: StatusFeed,
}

/// Where the icons' thread is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reader<W> {
    /// It has no window yet and reads everything once it has.
    Starting,
    /// It reads as its window hears of it. `is_told` while it was told and has
    /// not read, so many changes are one message.
    Listening { window: W, is_told: bool },
    /// It ended.
    Gone(StatusError),
}

struct State<W> {
    icons: BTreeMap<IconNumber, WantedIcon>,
    revision: u64,
    reader: Reader<W>,
    is_over: bool,
}

/// The icons the application wants shown, the newest picture of each.
///
/// The icons' thread compares it with what it shows, so a picture nobody saw is
/// passed over, and there is no queue. `W` is how its window is reached.
pub(super) struct WantedIcons<W: Send>(CrossThreadMutex<State<W>>);

/// What differs from what is shown.
pub(super) struct Difference {
    pub(super) gone: Vec<IconNumber>,
    pub(super) drawn: Vec<(IconNumber, WantedIcon)>,
    /// The application is done with icons.
    pub(super) is_over: bool,
}

impl<W: Copy + Send> WantedIcons<W> {
    pub(super) fn new() -> Self {
        Self(CrossThreadMutex::new(State {
            icons: BTreeMap::new(),
            revision: 0,
            reader: Reader::Starting,
            is_over: false,
        }))
    }

    /// Want the icon `id`. The window to tell, if one is to be told.
    pub(super) fn add(
        &self,
        id: &StatusIconId,
        drawing: StatusDrawing,
        feed: StatusFeed,
    ) -> Result<(IconNumber, Option<W>), StatusError> {
        let mut state = self.0.lock();
        if let Reader::Gone(error) = state.reader {
            return Err(error);
        }
        let mut number = IconNumber::preferred(id);
        // An application has a handful of icons, so a free number is near.
        while state.icons.contains_key(&number) {
            number = number.after();
        }
        let revision = state.next_revision();
        let icon = WantedIcon {
            revision,
            drawing,
            feed,
        };
        state.icons.insert(number, icon);
        Ok((number, state.tell_reader()))
    }

    /// Want `drawing` as the icon `number`. The window to tell.
    pub(super) fn redraw(&self, number: IconNumber, drawing: StatusDrawing) -> Option<W> {
        let (before, window) = {
            let mut state = self.0.lock();
            let revision = state.next_revision();
            let icon = state.icons.get_mut(&number)?;
            icon.revision = revision;
            let before = std::mem::replace(&mut icon.drawing, drawing);
            (before, state.tell_reader())
        };
        drop(before);
        window
    }

    /// Want the icon `number` no more. The window to tell.
    pub(super) fn remove(&self, number: IconNumber) -> Option<W> {
        let (before, window) = {
            let mut state = self.0.lock();
            (state.icons.remove(&number), state.tell_reader())
        };
        drop(before);
        window
    }

    /// Want no icon ever again. The window to tell.
    pub(super) fn finish(&self) -> Option<W> {
        let (before, window) = {
            let mut state = self.0.lock();
            state.is_over = true;
            (std::mem::take(&mut state.icons), state.tell_reader())
        };
        drop(before);
        window
    }

    /// `window` could not be told: it is told again with the next change.
    pub(super) fn mark_untold(&self) {
        let mut state = self.0.lock();
        if let Reader::Listening { is_told, .. } = &mut state.reader {
            *is_told = false;
        }
    }

    /// The icons' thread has its window, and reads next.
    pub(super) fn listen(&self, window: W) {
        self.0.lock().reader = Reader::Listening {
            window,
            is_told: true,
        };
    }

    /// The window of the icons' thread, while it has one.
    #[cfg(test)]
    pub(super) fn window(&self) -> Option<W> {
        let state = self.0.lock();
        match state.reader {
            Reader::Listening { window, .. } => Some(window),
            Reader::Starting | Reader::Gone(_) => None,
        }
    }

    /// The icons' thread ended: each icon still wanted ends with `error`, and so
    /// does each later one.
    pub(super) fn end(&self, error: StatusError) {
        let icons = {
            let mut state = self.0.lock();
            state.reader = Reader::Gone(error);
            std::mem::take(&mut state.icons)
        };
        // Outside the lock: a feed wakes the application's code.
        for icon in icons.into_values() {
            icon.feed.end(error);
        }
    }

    /// What is wanted and differs from `shown`, the revision of each icon that is.
    /// A change after this is told again.
    pub(super) fn differs_from(&self, shown: &BTreeMap<IconNumber, u64>) -> Difference {
        let mut state = self.0.lock();
        if let Reader::Listening { is_told, .. } = &mut state.reader {
            *is_told = false;
        }
        let is_gone = |number: &&IconNumber| !state.icons.contains_key(*number);
        let is_new = |(number, icon): &(&IconNumber, &WantedIcon)| {
            shown.get(*number) != Some(&icon.revision)
        };
        Difference {
            gone: shown.keys().filter(is_gone).copied().collect(),
            drawn: (state.icons.iter())
                .filter(is_new)
                .map(|(number, icon)| (*number, icon.clone()))
                .collect(),
            is_over: state.is_over,
        }
    }
}

impl<W: Copy> State<W> {
    fn next_revision(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    /// The window of a reader that does not know yet.
    fn tell_reader(&mut self) -> Option<W> {
        match &mut self.reader {
            Reader::Listening { window, is_told } => {
                (!std::mem::replace(is_told, true)).then_some(*window)
            }
            Reader::Starting | Reader::Gone(_) => None,
        }
    }
}

//! Where a contained panic was raised (ADR-0537).
//!
//! `catch_unwind` returns a payload without its location, which only the
//! panic hook sees. [`install_hook`] adds a hook that appends each raise to a
//! ring of the panicking thread; each catch of this module takes a `Mark`
//! before its closure runs and `claim`s the record of its own raise after it
//! catches, and the holder of the payload carries the location in a
//! `LocationSlot`. A resume records the carried location again, since
//! `resume_unwind` does not run the hook.
//!
//! All of it exists only with `debug_assertions`. A release build has no
//! hook and no ring, a `Mark` and a `LocationSlot` are zero-sized, and every
//! location is `None`. The ring and the hook's `Once` are the `diagnostic`
//! class of ADR-0097 §2: no behaviour reads them.

use std::any::Any;

/// The source position of a `panic!`, as the panic hook saw it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PanicLocation {
    file: Box<str>,
    line: u32,
    column: u32,
}

impl PanicLocation {
    /// A location at `file`, `line` and `column` (1-based, as `line!()` and
    /// `column!()` count).
    #[must_use]
    pub fn new(file: impl Into<Box<str>>, line: u32, column: u32) -> Self {
        Self {
            file: file.into(),
            line,
            column,
        }
    }

    /// The source file, as the compiler named it.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file
    }

    /// The 1-based line.
    #[must_use]
    pub const fn line(&self) -> u32 {
        self.line
    }

    /// The 1-based column.
    #[must_use]
    pub const fn column(&self) -> u32 {
        self.column
    }
}

impl std::fmt::Display for PanicLocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

/// Install the hook that records where each panic is raised, once per
/// process. The hook it found still runs after its own part, so the panic is
/// still printed.
///
/// Called while the thread unwinds it does nothing, since `take_hook` panics
/// there; a later call installs it. A build without `debug_assertions` has no
/// hook to install.
pub fn install_hook() {
    #[cfg(debug_assertions)]
    imp::install();
}

/// The location slot of a payload's holder; zero-sized without
/// `debug_assertions`.
#[derive(Default)]
pub(crate) struct LocationSlot {
    #[cfg(debug_assertions)]
    slot: Option<Box<PanicLocation>>,
}

impl LocationSlot {
    /// A slot with no location.
    pub(crate) const fn none() -> Self {
        Self {
            #[cfg(debug_assertions)]
            slot: None,
        }
    }

    /// The location, when the slot holds one.
    #[cfg_attr(
        not(debug_assertions),
        expect(clippy::unused_self, reason = "a release build has no slot to read")
    )]
    pub(crate) fn get(&self) -> Option<&PanicLocation> {
        #[cfg(debug_assertions)]
        return self.slot.as_deref();
        #[cfg(not(debug_assertions))]
        None
    }

    /// Move the location out, leaving none.
    pub(crate) fn take(&mut self) -> Self {
        std::mem::take(self)
    }
}

/// How far a thread's record of raises reached when a catch began.
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    #[cfg(debug_assertions)]
    seq: Option<u64>,
}

/// The mark a catch takes before it runs its closure.
#[inline]
pub(crate) fn mark() -> Mark {
    Mark {
        #[cfg(debug_assertions)]
        seq: imp::mark(),
    }
}

/// The location of the raise a catch that took `mark` caught as `payload`,
/// and the end of every record after `mark`: the run is over, so each raise
/// in it was this catch's or was caught inside the run.
#[cfg_attr(not(debug_assertions), inline)]
#[cfg_attr(debug_assertions, cold, inline(never))]
pub(crate) fn claim(mark: Mark, payload: &(dyn Any + Send)) -> LocationSlot {
    #[cfg(debug_assertions)]
    return LocationSlot {
        slot: mark
            .seq
            .and_then(|seq| imp::claim(seq, payload))
            .map(Box::new),
    };
    #[cfg(not(debug_assertions))]
    {
        let _ = (mark, payload);
        LocationSlot::none()
    }
}

/// Record that `payload`, located at `location`, is about to be resumed on
/// this thread, so the next catch claims it.
#[cfg_attr(not(debug_assertions), inline)]
#[cfg_attr(debug_assertions, cold, inline(never))]
pub(crate) fn record_resume(location: &LocationSlot, payload: &(dyn Any + Send)) {
    #[cfg(debug_assertions)]
    imp::record_resume(location.get().cloned(), payload);
    #[cfg(not(debug_assertions))]
    let _ = (location, payload);
}

/// Record that `payload` leaves its holder as a bare box, which keeps no
/// location: a record that names none, so a catch that later takes the
/// payload after a bare `resume_unwind` gives none rather than the line of
/// another raise with the same text.
#[cfg_attr(not(debug_assertions), inline)]
#[cfg_attr(debug_assertions, cold, inline(never))]
pub(crate) fn record_handed_on(payload: &(dyn Any + Send)) {
    #[cfg(debug_assertions)]
    imp::record_resume(None, payload);
    #[cfg(not(debug_assertions))]
    let _ = payload;
}
#[cfg(debug_assertions)]
mod imp {
    use std::any::{Any, TypeId};
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::hash::{Hash, Hasher};
    use std::sync::Once;

    use super::PanicLocation;
    use crate::panic::payload_text;

    /// How many raises a thread keeps before their catch.
    const RING_CAPACITY: usize = 16;

    struct Raise {
        seq: u64,
        location: Option<PanicLocation>,
        fingerprint: Fingerprint,
        resumed: bool,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Fingerprint {
        type_id: TypeId,
        text: u64,
    }

    fn fingerprint(payload: &(dyn Any + Send)) -> Fingerprint {
        let mut hasher = rustc_hash::FxHasher::default();
        payload_text(payload).hash(&mut hasher);
        Fingerprint {
            type_id: payload.type_id(),
            text: hasher.finish(),
        }
    }

    thread_local! {
        /// The number of raises recorded on this thread. A `Cell` with no
        /// destructor, so a catch run from another thread-local's destructor
        /// still reads it.
        static SEQ: Cell<u64> = const { Cell::new(0) };
        /// This thread's newest raises, oldest first.
        static RAISES: RefCell<VecDeque<Raise>> = const { RefCell::new(VecDeque::new()) };
        /// The `seq` of the newest record this thread's ring evicted: a catch
        /// whose run lost one cannot tell its raise from a same-text survivor.
        static EVICTED: Cell<u64> = const { Cell::new(0) };
    }

    static INSTALLED: Once = Once::new();

    pub(super) fn install() {
        if std::thread::panicking() {
            return;
        }
        INSTALLED.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let location = info
                    .location()
                    .map(|at| PanicLocation::new(at.file(), at.line(), at.column()));
                push(location, fingerprint(info.payload()), false);
                previous(info);
            }));
        });
    }

    pub(super) fn mark() -> Option<u64> {
        SEQ.try_with(Cell::get).ok()
    }

    fn push(location: Option<PanicLocation>, fingerprint: Fingerprint, resumed: bool) {
        // Without the hook no raise is recorded, so a resume would only fill the ring.
        if !INSTALLED.is_completed() {
            return;
        }
        // A thread that raised `u64::MAX` times stops recording rather than
        // reorder its records.
        let Ok(Some(seq)) = SEQ.try_with(|seq| {
            let next = seq.get().checked_add(1)?;
            seq.set(next);
            Some(next)
        }) else {
            return;
        };
        let _ = RAISES.try_with(|raises| {
            if let Ok(mut raises) = raises.try_borrow_mut() {
                if raises.len() == RING_CAPACITY
                    && let Some(evicted) = raises.pop_front()
                {
                    let _ = EVICTED.try_with(|newest| newest.set(evicted.seq));
                }
                raises.push_back(Raise {
                    seq,
                    location,
                    fingerprint,
                    resumed,
                });
            }
        });
    }

    pub(super) fn record_resume(location: Option<PanicLocation>, payload: &(dyn Any + Send)) {
        push(location, fingerprint(payload), true);
    }

    /// Whether the ring evicted a record raised after `mark`.
    fn evicted_after(mark: u64) -> bool {
        !EVICTED
            .try_with(Cell::get)
            .is_ok_and(|evicted| evicted <= mark)
    }

    pub(super) fn claim(mark: u64, payload: &(dyn Any + Send)) -> Option<PanicLocation> {
        RAISES
            .try_with(|raises| {
                let mut raises = raises.try_borrow_mut().ok()?;
                // Records are in `seq` order, so the run's records are a tail.
                let start = raises.partition_point(|raise| raise.seq <= mark);
                let own = fingerprint(payload);
                let mut candidates = raises
                    .range(start..)
                    .rev()
                    .filter(|raise| raise.fingerprint == own);
                let newest = candidates.next();
                let claimed = match newest {
                    Some(raise) if raise.resumed => raise.location.clone(),
                    Some(raise) if candidates.next().is_none() && !evicted_after(mark) => {
                        raise.location.clone()
                    }
                    _ => None,
                };
                raises.truncate(start);
                claimed
            })
            .ok()
            .flatten()
    }
}

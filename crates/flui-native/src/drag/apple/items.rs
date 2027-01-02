//! What the items of a UIKit drag offer, and the bytes of a drop as UIKit brings them, as plain
//! state: UIKit loads a representation on threads of its own, and only a load begun while the drop
//! is performed.

use std::sync::Arc;
use std::time::Instant;

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, WaitEnd};
use flui_platform::transfer::{TransferError, TransferFormat, TransferLimits, TransferPayload};

use crate::clipboard::apple::markup::{unmarked, unmarked_text};
use crate::clipboard::apple::media_type_of;
use crate::drag::offers::{MAX_OFFERED_TYPES, format_of, offered_types};

/// A file by its path, which names nothing outside the sandbox of the application it came from: an
/// item that is a file is offered by its contents.
const FILE_URL: &str = "public.file-url";

/// Where a part of a representation is: the item, and the type to load of it.
pub(super) type Part = (usize, String);

/// A representation the items of a drag offer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct OfferedRepresentation {
    pub(super) format: TransferFormat,
    /// One, or for a list of links one for each item that has a link.
    pub(super) parts: Vec<Part>,
}

/// What the items that name `types` offer, in the source's order, each format once.
pub(super) fn offered_representations(items: &[Vec<String>]) -> Vec<OfferedRepresentation> {
    let mut offered_representations: Vec<OfferedRepresentation> = Vec::new();
    for (item, types) in items.iter().enumerate() {
        for name in offered_types(types.iter().map(String::as_str)) {
            if name == FILE_URL {
                continue;
            }
            let Some(format) = format_of(&media_type_of(name)) else {
                continue;
            };
            let part = (item, name.to_owned());
            match offered_representations
                .iter()
                .position(|one| one.format == format)
            {
                Some(at) if format == TransferFormat::UriList => {
                    let links = &mut offered_representations[at];
                    if links.parts.last().is_some_and(|(last, _)| *last != item) {
                        links.parts.push(part);
                    }
                }
                None if offered_representations.len() < MAX_OFFERED_TYPES => {
                    offered_representations.push(OfferedRepresentation {
                        format,
                        parts: vec![part],
                    });
                }
                Some(_) | None => {}
            }
        }
    }
    offered_representations
}

/// The parts of each of `formats`, the offer's, as `items` hold them at the drop: a finger may have
/// added items to the drag since the offer was made. A format gone from the items has no part.
pub(super) fn parts_of(formats: &[TransferFormat], items: &[Vec<String>]) -> Vec<Vec<Part>> {
    let mut now = offered_representations(items);
    formats
        .iter()
        .map(|format| {
            now.iter_mut()
                .find(|one| one.format == *format)
                .map_or_default(|one| std::mem::take(&mut one.parts))
        })
        .collect()
}

/// One part of a representation on its way.
#[derive(Clone, Debug)]
enum Arriving {
    Awaited,
    /// Its length is admitted.
    Copying,
    Here(Arc<[u8]>),
}

/// One representation of a drop on its way.
#[derive(Debug)]
struct Load {
    parts: Vec<Arriving>,
    /// The bytes of the parts admitted, arrived or being copied.
    held: u64,
    /// The largest limit a request set, none before one.
    asked: u64,
    /// What it took of the drop's [`spare`](Loads::spare).
    borrowed: u64,
    /// Why it will not arrive whole.
    failed: Option<TransferError>,
}

impl Load {
    /// It will not arrive whole: what arrived of it is let go of, and what it took of `spare` given
    /// back.
    fn fail(&mut self, error: TransferError, spare: &mut u64) {
        self.failed = Some(error);
        self.parts.fill(Arriving::Awaited);
        self.held = 0;
        *spare += std::mem::take(&mut self.borrowed);
    }
}

#[derive(Debug)]
struct Loads {
    representations: Vec<Load>,
    /// The bytes the representations may still hold past what was asked of them.
    spare: u64,
    /// The target concluded the drop: nothing more is kept.
    closed: bool,
}

/// The representations of one drop, each arriving on a thread of UIKit's and waited for on a read's.
///
/// UIKit loads only what is asked of it while the drop is performed, and a target may ask later, so
/// every representation is loaded. Each is kept within the largest limit a request set for it, and past
/// that all of them share the limit of a request that sets none.
#[derive(Debug)]
pub(super) struct Arrivals {
    loads: CrossThreadMutex<Loads>,
    changed: CrossThreadCondvar,
}

impl Arrivals {
    /// The representations made of `parts` each.
    pub(super) fn new(parts: impl IntoIterator<Item = usize>) -> Self {
        let loads = parts
            .into_iter()
            .map(|parts| Load {
                parts: vec![Arriving::Awaited; parts],
                held: 0,
                asked: 0,
                borrowed: 0,
                failed: (parts == 0).then_some(TransferError::SourceGone),
            })
            .collect();
        Self {
            loads: CrossThreadMutex::new(Loads {
                representations: loads,
                spare: TransferLimits::default().max_bytes,
                closed: false,
            }),
            changed: CrossThreadCondvar::new(),
        }
    }

    /// A request for representation `index` within `limits` was made.
    pub(super) fn ask(&self, index: usize, limits: TransferLimits) {
        let mut loads = self.loads.lock();
        let Loads {
            representations: loads,
            spare,
            ..
        } = &mut *loads;
        if let Some(load) = loads.get_mut(index) {
            load.asked = load.asked.max(limits.max_bytes);
            let borrowed = load.held.saturating_sub(load.asked);
            *spare += load.borrowed - borrowed;
            load.borrowed = borrowed;
        }
    }

    /// A part arrived: its length and how to copy it, or `None` where its load failed. It is copied
    /// with no lock held, once its length is admitted.
    pub(super) fn arrive(
        &self,
        index: usize,
        part: usize,
        data: Option<(u64, impl FnOnce() -> Arc<[u8]>)>,
    ) {
        let copy = {
            let mut loads = self.loads.lock();
            let Loads {
                representations: loads,
                spare,
                closed,
            } = &mut *loads;
            let Some(load) = loads.get_mut(index).filter(|_| !*closed) else {
                return;
            };
            // A source may answer a load twice.
            let awaited = matches!(load.parts.get(part), Some(Arriving::Awaited));
            if load.failed.is_some() || !awaited {
                return;
            }
            match data {
                None => {
                    load.fail(TransferError::SourceGone, spare);
                    None
                }
                Some((len, copy)) => {
                    let held = load.held.saturating_add(len);
                    let borrowed = held.saturating_sub(load.asked);
                    let left = load.borrowed + *spare;
                    if borrowed > left {
                        let refused = TransferError::TooLarge {
                            actual: held,
                            limit: load.asked.saturating_add(left),
                        };
                        load.fail(refused, spare);
                        None
                    } else {
                        *spare = left - borrowed;
                        load.borrowed = borrowed;
                        load.held = held;
                        load.parts[part] = Arriving::Copying;
                        Some(copy)
                    }
                }
            }
        };
        if let Some(copy) = copy {
            let bytes = copy();
            let mut loads = self.loads.lock();
            if !loads.closed
                && let Some(slot) = (loads.representations.get_mut(index))
                    .filter(|load| load.failed.is_none())
                    .and_then(|load| load.parts.get_mut(part))
            {
                *slot = Arriving::Here(bytes);
            }
        }
        self.changed.notify_all();
    }

    /// The parts of representation `index`, waited for until `deadline`.
    ///
    /// # Errors
    ///
    /// Why it did not arrive: a load failed, its bytes pass `limits`, the drop was concluded, or the
    /// deadline passed.
    pub(super) fn wait(
        &self,
        index: usize,
        limits: TransferLimits,
        deadline: Instant,
    ) -> Result<Vec<Arc<[u8]>>, TransferError> {
        let mut loads = self.loads.lock();
        let end = self.changed.wait_while_until(
            &mut loads,
            |loads| {
                !loads.closed
                    && loads.representations.get(index).is_some_and(|load| {
                        let here = |part: &Arriving| matches!(part, Arriving::Here(_));
                        load.failed.is_none() && !load.parts.iter().all(here)
                    })
            },
            deadline,
        );
        let load = (!loads.closed)
            .then(|| loads.representations.get(index))
            .flatten()
            .ok_or(TransferError::SourceGone)?;
        if let Some(failed) = &load.failed {
            return Err(match *failed {
                // Refused for all that may ask, so for this request within its own limit.
                TransferError::TooLarge { actual, limit } => TransferError::TooLarge {
                    actual,
                    limit: limit.min(limits.max_bytes),
                },
                _ => failed.clone(),
            });
        }
        if end == WaitEnd::TimedOut {
            return Err(TransferError::TimedOut);
        }
        limits.enforce(load.held)?;
        let bytes = load.parts.iter().filter_map(|part| match part {
            Arriving::Here(bytes) => Some(Arc::clone(bytes)),
            Arriving::Awaited | Arriving::Copying => None,
        });
        Ok(bytes.collect())
    }

    /// The target is done with the drop: what arrived is let go of and what arrives is not kept.
    pub(super) fn close(&self) {
        let mut loads = self.loads.lock();
        loads.closed = true;
        let gone = std::mem::take(&mut loads.representations);
        drop(loads);
        drop(gone);
        self.changed.notify_all();
    }

    #[cfg(target_os = "ios")]
    pub(super) fn is_closed(&self) -> bool {
        self.loads.lock().closed
    }
}

/// The payload the `parts` of a representation carry for `format`.
///
/// # Errors
///
/// [`TransferError::Decode`] for text that is not UTF-8, or a link that is not one line of it;
/// [`TransferError::TooLarge`] for links whose list passes `limits` with its line ends.
pub(super) fn payload(
    format: &TransferFormat,
    parts: &[Arc<[u8]>],
    limits: TransferLimits,
) -> Result<TransferPayload, TransferError> {
    let undecoded = || TransferError::Decode {
        format: format.clone(),
    };
    let whole = || parts.first().map_or_default(Arc::clone);
    let text = |bytes: &[u8]| {
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| undecoded())
    };
    Ok(match format {
        TransferFormat::Text => TransferPayload::Text(text(&whole())?),
        TransferFormat::Html => TransferPayload::Html(unmarked_text(text(&whole())?)),
        TransferFormat::Image { mime } | TransferFormat::Custom { mime } => {
            TransferPayload::Custom {
                mime: mime.clone(),
                bytes: if mime.essence() == "text/html" {
                    Arc::from(unmarked(&whole()))
                } else {
                    whole()
                },
            }
        }
        TransferFormat::UriList => {
            let mut list = String::new();
            for part in parts {
                let uri = text(part)?;
                if uri.is_empty() || uri.contains(char::is_control) {
                    return Err(undecoded());
                }
                list.push_str(&uri);
                list.push_str("\r\n");
            }
            limits.enforce(list.len() as u64)?;
            TransferPayload::Custom {
                mime: flui_platform::transfer::Mime::new("text/uri-list"),
                bytes: Arc::from(list.into_bytes()),
            }
        }
    })
}

#[cfg(test)]
mod tests;

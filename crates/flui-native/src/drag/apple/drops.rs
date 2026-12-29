//! The drag over the application's views and the drops taken from it, as plain state: each call of
//! AppKit becomes the [`DragDropEvent`]s it delivers and the answer it returns.

use std::sync::Arc;

use flui_foundation::DataTransferId;
use flui_foundation::geometry::Point;
use flui_platform::DragDropEvent;
use flui_platform::transfer::data::{
    DataTransferOffer, DropFeedback, RepresentationDescriptor, RepresentationIndex,
    TransferActions, TransferError, TransferFormat,
};
use rustc_hash::FxHashMap;

use crate::drag::offers::OfferTable;

/// The formats a drag whose pasteboard names `types` offers, in the source's order, each once. A
/// type that is neither an identifier the pasteboard table knows nor a media type is left out: the
/// names AppKit keeps for older applications beside the identifiers, and a source's private ones.
#[cfg(any(target_os = "macos", test))]
pub(super) fn offered<'a>(types: impl IntoIterator<Item = &'a str>) -> Vec<TransferFormat> {
    let mut offered: Vec<TransferFormat> = Vec::new();
    for name in crate::drag::offers::offered_types(types) {
        if let Some(format) =
            crate::drag::offers::format_of(&crate::clipboard::apple::media_type_of(name))
            && !offered.contains(&format)
        {
            offered.push(format);
        }
    }
    offered
}

/// Where a drag is over the application and how, as one call of AppKit reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct At {
    /// In the window's logical pixels, from its top left.
    pub(super) position: Point<f64>,
    /// What the source permits now.
    pub(super) allowed: TransferActions,
}

/// The drag over a view.
#[derive(Debug)]
struct Hover<V> {
    over: V,
    id: DataTransferId,
    formats: Arc<[RepresentationDescriptor]>,
    at: At,
}

/// The drag over one of the application's views, `V` the view, and the drops not yet concluded, `D`
/// what each is read from.
#[derive(Debug)]
pub(super) struct Drops<V, D> {
    table: OfferTable,
    /// The answer each live offer's target last cached.
    feedback: FxHashMap<DataTransferId, DropFeedback>,
    /// One drag at a time: macOS has no more, and on an iPad, which may, the last to enter.
    hover: Option<Hover<V>>,
    dropped: FxHashMap<DataTransferId, (D, Arc<[RepresentationDescriptor]>)>,
}

// Not derived: a derive would ask for `V: Default` and `D: Default`.
impl<V, D> Default for Drops<V, D> {
    fn default() -> Self {
        Self {
            table: OfferTable::default(),
            feedback: FxHashMap::default(),
            hover: None,
            dropped: FxHashMap::default(),
        }
    }
}

/// What a view delivers to its window.
pub(super) type Event<V> = (V, DragDropEvent);

impl<V: Clone + PartialEq, D> Drops<V, D> {
    /// `draggingEntered:` of the view `over`. A drag that never left another view, or a window that
    /// went from under it, leaves it first.
    pub(super) fn enter(&mut self, over: V, formats: Vec<TransferFormat>, at: At) -> Vec<Event<V>> {
        let mut events: Vec<Event<V>> = self.leave(|_| true).into_iter().collect();
        let formats: Arc<[RepresentationDescriptor]> = formats
            .into_iter()
            .map(|format| RepresentationDescriptor {
                format,
                declared_len: None,
            })
            .collect();
        let id = self.table.mint(Arc::clone(&formats));
        self.feedback.insert(id, DropFeedback::default());
        events.push((
            over.clone(),
            DragDropEvent::Entered {
                offer: DataTransferOffer::new(id, Arc::clone(&formats)),
                allowed: at.allowed,
                position: Some(at.position),
            },
        ));
        self.hover = Some(Hover {
            over,
            id,
            formats,
            at,
        });
        events
    }

    /// `draggingUpdated:` of the view `over`, which AppKit repeats while the drag rests: nothing is
    /// delivered until something changed.
    pub(super) fn update(&mut self, over: &V, at: At) -> Option<Event<V>> {
        let hover = self.hover.as_mut().filter(|hover| hover.over == *over)?;
        if hover.at == at {
            return None;
        }
        hover.at = at;
        let moved = DragDropEvent::Moved {
            id: hover.id,
            allowed: at.allowed,
            position: at.position,
        };
        Some((hover.over.clone(), moved))
    }

    /// The one action a drop on `over` would take now; `None` refuses it.
    pub(super) fn answer(&self, over: &V) -> Option<TransferActions> {
        let hover = self.hover.as_ref().filter(|hover| hover.over == *over)?;
        (self.feedback.get(&hover.id)?).resolve(hover.at.allowed)
    }

    /// The drag leaves the view it is over, if `gone` names that one: a call for a view it already
    /// left says nothing of the one it is over now.
    pub(super) fn leave(&mut self, gone: impl FnOnce(&V) -> bool) -> Option<Event<V>> {
        let hover = self.hover.take_if(|hover| gone(&hover.over))?;
        self.retire(hover.id);
        Some((hover.over, DragDropEvent::Exited { id: hover.id }))
    }

    /// The formats offered of the drag over `over`.
    #[cfg(target_os = "ios")]
    pub(super) fn formats(&self, over: &V) -> Option<Vec<TransferFormat>> {
        let hover = self.hover.as_ref().filter(|hover| hover.over == *over)?;
        Some(hover.formats.iter().map(|one| one.format.clone()).collect())
    }

    /// `performDragOperation:` of the view `over`: the event it delivers and whether the drop is
    /// taken, to be read from `data` until the target concludes it; `None` where no drag is over
    /// the view.
    pub(super) fn perform(&mut self, over: &V, at: At, data: D) -> Option<(Event<V>, bool)> {
        self.hover.as_mut().filter(|hover| hover.over == *over)?.at = at;
        let Some(action) = self.answer(over) else {
            return self.leave(|_| true).map(|exited| (exited, false));
        };
        let hover = self.hover.take()?;
        self.dropped.insert(hover.id, (data, hover.formats));
        let dropped = DragDropEvent::Dropped {
            id: hover.id,
            action,
            position: Some(at.position),
        };
        Some(((hover.over, dropped), true))
    }

    /// What representation `index` of `id` is read from.
    ///
    /// # Errors
    ///
    /// [`TransferError::SourceGone`] before the drop, when there is nothing to read yet;
    /// [`TransferError::StaleOffer`] for a retired offer; [`TransferError::UnknownRepresentation`]
    /// past the offer's.
    pub(super) fn source(
        &self,
        id: DataTransferId,
        index: RepresentationIndex,
    ) -> Result<(&D, &TransferFormat), TransferError> {
        let Some((data, formats)) = self.dropped.get(&id) else {
            return Err(if self.feedback.contains_key(&id) {
                TransferError::SourceGone
            } else {
                TransferError::StaleOffer(id)
            });
        };
        let descriptor = formats
            .get(usize::from(index.0))
            .ok_or(TransferError::UnknownRepresentation { id, index })?;
        Ok((data, &descriptor.format))
    }

    /// The target's answer for the live offer `id`.
    pub(super) fn update_feedback(&mut self, id: DataTransferId, feedback: DropFeedback) {
        if let Some(cached) = self.feedback.get_mut(&id) {
            *cached = feedback;
        }
    }

    /// The target is done with `id`: its offer retires. A target that concludes a drag still over
    /// it hears no more of it. Returns what a drop was read from.
    pub(super) fn conclude(&mut self, id: DataTransferId) -> Option<D> {
        self.hover.take_if(|hover| hover.id == id);
        self.retire(id)
    }

    fn retire(&mut self, id: DataTransferId) -> Option<D> {
        let _ = self.table.retire(id);
        self.feedback.remove(&id);
        self.dropped.remove(&id).map(|(data, _)| data)
    }
}

#[cfg(test)]
mod tests;

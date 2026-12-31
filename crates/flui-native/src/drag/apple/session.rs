//! A drag that starts in a window of the application, as plain state: what its pasteboard items
//! hold, who serves its data, and how it ended.

use std::borrow::Cow;
use std::cell::RefCell;

use flui_foundation::panic::{FirstPanic, catch};
use flui_platform::transfer::data::{
    DropConclusion, RepresentationIndex, TransferActions, TransferError, TransferFormat,
    TransferLimits, TransferPayload,
};
use flui_platform::transfer::drag::{OsDragEnd, OsDragEndHook, OsDragProvider, OsDragTerms};

use crate::clipboard::apple::item_type_of;
use crate::clipboard::apple::markup::marked;
use crate::owner::panic_boundary::contain_owner_callback;

/// One item of the drag's pasteboard.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Item {
    /// The file or link the item is, with the type it is written under.
    pub(super) uri: Option<(&'static str, String)>,
    /// What the source is asked for when a target reads it, by type.
    pub(super) promised: Vec<(String, RepresentationIndex)>,
}

/// The items of a drag that offers `terms`: one for each URI `list` names, since the system counts what is
/// dragged by its items, the first of them with every other representation as well.
fn items(terms: &OsDragTerms, list: Option<&TransferPayload>) -> Vec<Item> {
    let mut items: Vec<Item> = uris(list)
        .map(|uri| {
            let file = uri
                .get(..5)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"));
            let kind = if file {
                "public.file-url"
            } else {
                "public.url"
            };
            Item {
                uri: Some((kind, uri.to_owned())),
                promised: Vec::new(),
            }
        })
        .collect();
    if items.is_empty() {
        items.push(Item::default());
    }
    items[0].promised = terms
        .indexed()
        .filter(|(_, one)| one.format != TransferFormat::UriList && !one.format.is_drag_identity())
        .map(|(index, one)| (item_type_of(media_type(&one.format)).into_owned(), index))
        .collect();
    items
}

/// The items of a drag that offers `terms`, with the URI list read from `provider` now, since the system
/// counts what is dragged by its items.
pub(super) fn items_from(terms: &OsDragTerms, provider: &mut OsDragProvider) -> Vec<Item> {
    let mut failure = FirstPanic::new();
    let list = terms
        .indexed()
        .find(|(_, one)| one.format == TransferFormat::UriList)
        .and_then(|(index, _)| failure.contain(|| provider(index).ok()).flatten());
    if failure.is_held() {
        drop(failure);
        contain_owner_callback(|| tracing::error!("a drag's provider panicked"));
    }
    items(terms, list.as_ref())
}

fn media_type(format: &TransferFormat) -> &str {
    match format {
        TransferFormat::Image { mime } | TransferFormat::Custom { mime } => mime.as_str(),
        TransferFormat::Text | TransferFormat::Html | TransferFormat::UriList => format.essence(),
    }
}

/// The URIs of a list (RFC 2483), its comments left out.
fn uris(list: Option<&TransferPayload>) -> impl Iterator<Item = &str> {
    let text = match list {
        Some(TransferPayload::Custom { bytes, .. }) => std::str::from_utf8(bytes).unwrap_or(""),
        Some(TransferPayload::Text(text)) => text,
        _ => "",
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// The bytes a representation is written as: markup behind the mark that says it is UTF-8, as the
/// clipboard writes it.
pub(super) fn bytes_of(payload: &TransferPayload) -> Cow<'_, [u8]> {
    match payload {
        TransferPayload::Text(text) => Cow::Borrowed(text.as_bytes()),
        TransferPayload::Html(markup) => Cow::Owned(marked(markup.as_bytes())),
        TransferPayload::Custom { mime, bytes } if mime.essence() == "text/html" => {
            Cow::Owned(marked(bytes))
        }
        TransferPayload::Custom { bytes, .. } => Cow::Borrowed(bytes),
    }
}

/// The source's data: a closure of the application that may ask for more of it, or conclude the drop it
/// serves, while it runs.
enum Provider {
    Held(OsDragProvider),
    /// Out of its place while it runs.
    Serving,
    /// Nobody asks any more.
    Gone,
}

impl Provider {
    /// The closure, to run with no borrow held and [give back](Self::give_back).
    ///
    /// # Errors
    ///
    /// [`TransferError::Busy`] while it runs; [`TransferError::SourceGone`] once it was let go.
    pub(super) fn take(&mut self) -> Result<OsDragProvider, TransferError> {
        match std::mem::replace(self, Self::Serving) {
            Self::Held(provider) => Ok(provider),
            Self::Serving => Err(TransferError::Busy),
            Self::Gone => {
                *self = Self::Gone;
                Err(TransferError::SourceGone)
            }
        }
    }

    /// `provider` ran. It is handed back to be dropped where it was let go meanwhile.
    #[must_use]
    pub(super) fn give_back(&mut self, provider: OsDragProvider) -> Option<OsDragProvider> {
        if matches!(self, Self::Gone) {
            return Some(provider);
        }
        *self = Self::Held(provider);
        None
    }

    /// Nobody asks any more: the closure, to be dropped, unless it runs now.
    #[must_use]
    pub(super) fn let_go(&mut self) -> Option<OsDragProvider> {
        match std::mem::replace(self, Self::Gone) {
            Self::Held(provider) => Some(provider),
            Self::Serving | Self::Gone => None,
        }
    }
}

/// The end of a drag, told to its source once: as the system ends the session, or, where a view of the
/// application took the drop, once that view's target has the data too, since a source that hears of a
/// move deletes its original (ADR-0312 §4).
struct Ending {
    hook: Option<OsDragEndHook>,
    allowed: TransferActions,
    /// How the session ended, by what its target answered.
    session: Option<OsDragEnd>,
    /// The action a view of the application took the drop with, and what became of it.
    own_drop: Option<(TransferActions, Option<DropConclusion>)>,
}

/// The end of a drag, and the hook it is told to.
type Told = Option<(OsDragEndHook, OsDragEnd)>;

impl Ending {
    pub(super) fn new(allowed: TransferActions, hook: OsDragEndHook) -> Self {
        Self {
            hook: Some(hook),
            allowed,
            session: None,
            own_drop: None,
        }
    }

    /// A view of the application takes the drop.
    pub(super) fn dropped_here(&mut self, action: TransferActions) {
        self.own_drop = Some((action, None));
    }

    /// The target of the application is done with the drop.
    pub(super) fn concluded(&mut self, conclusion: DropConclusion) -> Told {
        self.own_drop.as_mut()?.1.get_or_insert(conclusion);
        self.told()
    }

    /// The system ended the session, its target having answered `action`.
    pub(super) fn session_ended(&mut self, action: Option<TransferActions>) -> Told {
        let end = action
            .filter(|action| self.allowed.contains(*action))
            .map_or(OsDragEnd::Cancelled, OsDragEnd::Dropped);
        self.session.get_or_insert(end);
        self.told()
    }

    fn told(&mut self) -> Told {
        let answered = self.session?;
        let end = match self.own_drop {
            Some((_, None)) => return None,
            Some((action, Some(DropConclusion::Taken))) => OsDragEnd::Dropped(action),
            Some((_, Some(DropConclusion::Failed))) => OsDragEnd::Cancelled,
            None => answered,
        };
        Some((self.hook.take()?, end))
    }

    /// The system will say nothing more of the session, which ended nowhere unless a target of the
    /// application took the drop.
    pub(super) fn abandoned(&mut self) -> Told {
        self.session.get_or_insert(OsDragEnd::Cancelled);
        self.told()
    }

    /// Whether a target of the application took the drop and is not done with it.
    #[cfg(any(target_os = "ios", test))]
    fn awaits_target(&self) -> bool {
        matches!(self.own_drop, Some((_, None)))
    }

    /// Nobody holds the drag any more, so no target concludes it either.
    fn dropped(&mut self) -> Told {
        if let Some((_, unread @ None)) = &mut self.own_drop {
            *unread = Some(DropConclusion::Failed);
        }
        self.abandoned()
    }
}

/// A drag of the application: what it offers and who hears of its end. The views it passes over
/// know it by the object its session names, so its data never crosses to them through the system.
pub(super) struct OwnDrag {
    pub(super) formats: Vec<TransferFormat>,
    pub(super) allowed: TransferActions,
    provider: RefCell<Provider>,
    /// By the type of an item it is asked for.
    promised: Vec<(String, RepresentationIndex)>,
    ending: RefCell<Ending>,
}

impl OwnDrag {
    /// The drag that offers `terms`, whose first item promises `promised`.
    pub(super) fn new(
        terms: &OsDragTerms,
        promised: Vec<(String, RepresentationIndex)>,
        provider: OsDragProvider,
        on_end: OsDragEndHook,
    ) -> Self {
        Self {
            formats: (terms.representations().iter())
                .map(|one| one.format.clone())
                .collect(),
            allowed: terms.allowed(),
            provider: RefCell::new(Provider::Held(provider)),
            promised,
            ending: RefCell::new(Ending::new(terms.allowed(), on_end)),
        }
    }

    /// Whether it offers nothing to another application.
    #[cfg(any(target_os = "ios", test))]
    pub(super) fn is_of_the_application(&self) -> bool {
        self.formats.iter().all(TransferFormat::is_drag_identity)
    }

    /// The types its first item promises, in the source's order.
    pub(super) fn promised(&self) -> impl Iterator<Item = &str> {
        self.promised.iter().map(|(name, _)| name.as_str())
    }

    /// The payload promised under the type `name`, whole: the application that reads it bounds what
    /// it reads.
    pub(super) fn serve_type(&self, name: &str) -> Option<TransferPayload> {
        let (_, index) = self.promised.iter().find(|(kind, _)| kind == name)?;
        let everything = TransferLimits::default().with_max_bytes(u64::MAX);
        self.serve(*index, everything).ok()
    }

    /// The payload of representation `index`, from the source.
    pub(super) fn serve(
        &self,
        index: RepresentationIndex,
        limits: TransferLimits,
    ) -> Result<TransferPayload, TransferError> {
        let mut provider = self.provider.borrow_mut().take()?;
        let served = catch(|| provider(index));
        let gone = self.provider.borrow_mut().give_back(provider);
        contain_owner_callback(|| drop(gone));
        let payload = served.unwrap_or_else(|failure| {
            drop(failure);
            contain_owner_callback(|| tracing::error!("a drag's provider panicked"));
            Err(TransferError::SourceGone)
        })?;
        limits.enforce(payload.byte_len())?;
        Ok(payload)
    }

    /// Nobody asks for the data any more.
    fn let_go(&self) {
        let provider = self.provider.borrow_mut().let_go();
        contain_owner_callback(|| drop(provider));
    }

    pub(super) fn dropped_here(&self, action: TransferActions) {
        self.ending.borrow_mut().dropped_here(action);
    }

    /// It was let go over a window of the application where nothing took it. The system hears of no
    /// refusal then, and says that the drop went as it was answered before.
    #[cfg(any(target_os = "ios", test))]
    pub(super) fn missed_here(&self) {
        self.dropped_here(TransferActions::empty());
        self.concluded(DropConclusion::Failed);
    }

    pub(super) fn concluded(&self, conclusion: DropConclusion) {
        self.let_go();
        let told = self.ending.borrow_mut().concluded(conclusion);
        tell(told);
    }

    pub(super) fn session_ended(&self, action: Option<TransferActions>) {
        if action.is_none() {
            // No target asks for the data of a drag that dropped on nothing.
            self.let_go();
        }
        let told = self.ending.borrow_mut().session_ended(action);
        tell(told);
    }

    /// Nothing more comes of the drag from the system: its source hears that it was cancelled, unless it
    /// heard of its end already or a target of the application took it. That target may read on after the
    /// source's window closed, and its conclusion is the end.
    #[cfg(any(target_os = "ios", test))]
    pub(super) fn abandon(&self) {
        let (told, awaited) = {
            let mut ending = self.ending.borrow_mut();
            (ending.abandoned(), ending.awaits_target())
        };
        tell(told);
        if !awaited {
            self.let_go();
        }
    }
}

impl Drop for OwnDrag {
    fn drop(&mut self) {
        let told = self.ending.borrow_mut().dropped();
        tell(told);
        self.let_go();
    }
}

/// The hook is the runtime's, told with no borrow held.
fn tell(told: Told) {
    if let Some((hook, end)) = told {
        contain_owner_callback(|| hook(end));
    }
}

#[cfg(test)]
pub(super) mod tests;

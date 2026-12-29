//! A drag that starts in a window of the application, as plain state: what its pasteboard items
//! hold, and how it ended.

use flui_platform::transfer::data::{
    DropConclusion, RepresentationIndex, TransferActions, TransferFormat, TransferPayload,
};
use flui_platform::transfer::drag::{OsDragEnd, OsDragEndHook, OsDragTerms};

use crate::clipboard::apple::item_type_of;

/// The type every drag of FLUI carries and every view takes, so that a view hears a drag that offers
/// nothing but media types of an application's own.
pub(super) const MARK: &str = "dev.flui.drag-session";

/// One item of the drag's pasteboard.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Item {
    /// The file or link the item is, with the type it is written under.
    pub(super) uri: Option<(&'static str, String)>,
    /// What the source is asked for when a target reads it, by type.
    pub(super) promised: Vec<(String, RepresentationIndex)>,
}

/// The items of a drag that offers `terms`: one for each URI `list` names, since AppKit counts what is
/// dragged by its items, the first of them with every other representation as well.
pub(super) fn items(terms: &OsDragTerms, list: Option<&TransferPayload>) -> Vec<Item> {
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

/// The end of a drag, told to its source once: as AppKit ends the session, or, where a view of the
/// application took the drop, once that view's target has the data too, since a source that hears of a
/// move deletes its original (ADR-0312 §4).
pub(super) struct Ending {
    hook: Option<OsDragEndHook>,
    allowed: TransferActions,
    /// The session ended, with the action its target answered.
    session: Option<Option<TransferActions>>,
    /// The action a view of the application took the drop with, and what became of it.
    own_drop: Option<(TransferActions, Option<DropConclusion>)>,
}

/// The end of a drag, and the hook it is told to.
pub(super) type Told = Option<(OsDragEndHook, OsDragEnd)>;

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

    /// AppKit ended the session, its target having answered `action`.
    pub(super) fn session_ended(&mut self, action: Option<TransferActions>) -> Told {
        self.session.get_or_insert(action);
        self.told()
    }

    fn told(&mut self) -> Told {
        let answered = self.session?;
        let end = match self.own_drop {
            Some((_, None)) => return None,
            Some((action, Some(DropConclusion::Taken))) => OsDragEnd::Dropped(action),
            Some((_, Some(DropConclusion::Failed))) => OsDragEnd::Cancelled,
            None => answered
                .filter(|action| self.allowed.contains(*action))
                .map_or(OsDragEnd::Cancelled, OsDragEnd::Dropped),
        };
        Some((self.hook.take()?, end))
    }

    /// The drag goes with nothing more to come: its source hears that it was cancelled, if it heard
    /// nothing yet.
    pub(super) fn abandoned(&mut self) -> Told {
        Some((self.hook.take()?, OsDragEnd::Cancelled))
    }
}

#[cfg(test)]
mod tests;

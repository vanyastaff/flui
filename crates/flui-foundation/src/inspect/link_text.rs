//! Reading a [`Link`] back from the text it writes.

use core::num::{NonZeroU32, NonZeroU64};
use core::str::FromStr;

use crate::generation::{Count, Generation, SlotName};
use crate::id::{ElementId, SemanticsId};

use super::tree::{Link, SceneLayer};

/// Text that is not a [`Link`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{text}` is not a link to a node")]
pub struct ParseLinkError {
    text: String,
}

impl ParseLinkError {
    fn of(text: &str) -> Self {
        Self {
            text: text.to_owned(),
        }
    }
}

/// A slot and the generation after the dot, when there is one: `12.4`, `12`.
fn slot_and_generation(text: &str) -> Option<(u64, Option<NonZeroU64>)> {
    let (slot, generation) = match text.split_once('.') {
        Some((slot, generation)) => (slot, Some(generation)),
        None => (text, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(slot) || generation.is_some_and(|generation| !digits(generation)) {
        return None;
    }
    let generation = match generation {
        // A first generation prints no suffix, so a written one is another spelling of the same
        // node: refused, so every node has one text.
        Some(generation) => {
            Some(NonZeroU64::new(generation.parse::<u64>().ok()?).filter(|g| g.get() > 1)?)
        }
        None => None,
    };
    Some((slot.parse::<u64>().ok()?, generation))
}

impl FromStr for Link {
    type Err = ParseLinkError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = || ParseLinkError::of(text);
        let prefix = text.chars().next().ok_or_else(error)?;
        let body = &text[prefix.len_utf8()..];
        if prefix == 'l' {
            return layer_of(body).map(Self::Layer).ok_or_else(error);
        }
        let (slot, generation) = slot_and_generation(body).ok_or_else(error)?;
        let generation32 = || generation32(generation).ok_or_else(error);
        Ok(match prefix {
            'v' => Self::Element(ElementId::new_gen(
                u32::try_from(slot).map_err(|_| error())?,
                generation32()?,
            )),
            'r' => Self::Render(
                SlotName::new(
                    u32::try_from(slot).map_err(|_| error())?,
                    render_count(generation).ok_or_else(error)?,
                )
                .ok_or_else(error)?,
            ),
            's' if generation.is_none() => Self::Semantics(
                SemanticsId::new_checked(usize::try_from(slot).map_err(|_| error())?)
                    .ok_or_else(error)?,
            ),
            _ => return Err(error()),
        })
    }
}

/// The count a render link's suffix names, the first when there is none: a count past a
/// sealed key's width names no render object.
fn render_count(count: Option<NonZeroU64>) -> Option<Count> {
    let count = u32::try_from(count.map_or(1, NonZeroU64::get)).ok()?;
    Count::try_from(NonZeroU32::new(count)?).ok()
}

/// The generation a parsed suffix names, the first when there is none.
fn generation32(generation: Option<NonZeroU64>) -> Option<Generation> {
    let generation = u32::try_from(generation.map_or(1, NonZeroU64::get)).ok()?;
    Generation::try_from(NonZeroU32::new(generation)?).ok()
}

/// A decimal number with no sign, no leading zero and no other spelling.
fn number(text: &str) -> Option<u64> {
    let canonical = text == "0"
        || (!text.starts_with('0') && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()));
    canonical.then(|| text.parse::<u64>().ok()).flatten()
}

/// A layer's text after its prefix: `7:4.2:3`, `7:4`.
fn layer_of(body: &str) -> Option<SceneLayer> {
    let (scene, node) = body.split_once(':')?;
    let scene = NonZeroU64::new(number(scene)?)?;
    let (node, entry) = match node.split_once(':') {
        Some((node, entry)) => (node, Some(u32::try_from(number(entry)?).ok()?)),
        None => (node, None),
    };
    let (slot, generation) = slot_and_generation(node)?;
    Some(SceneLayer {
        scene,
        slot: u32::try_from(slot).ok()?,
        generation: generation32(generation)?,
        entry,
    })
}

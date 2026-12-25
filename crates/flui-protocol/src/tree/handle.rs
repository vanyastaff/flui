//! The handles of windows and elements: a place, and which of the things that stood in it is meant.

use std::fmt;
use std::num::NonZeroU64;

use crate::version::canonical_decimal;

/// Set in the packed number of a region that a render object marks inside itself, such as a link in a
/// text or a bar of a painted chart: regions have places of their own, apart from those of
/// render objects.
const REGION: u64 = 1 << 63;

/// The packed number of the first thing that stands in the place `slot`.
const FIRST: u64 = 1 << 32;

/// The packed number of `n`, counted from 1 with none reused.
pub(super) const fn nth(n: u32) -> Option<NonZeroU64> {
    match n.checked_sub(1) {
        Some(slot) => NonZeroU64::new(FIRST | slot as u64),
        None => None,
    }
}

/// `packed` as a handle's number: one that says which of the things in its place is meant, and is of a
/// region only where `regions` have handles.
pub(super) const fn admitted(packed: u64, regions: bool) -> Option<NonZeroU64> {
    if packed & !REGION < FIRST || (packed & REGION != 0 && !regions) {
        return None;
    }
    NonZeroU64::new(packed)
}

/// Writes `packed` behind its handle's prefix: `12`, `12.3` for the third thing that stands in its
/// place, `12r` for a region.
pub(super) fn write(f: &mut fmt::Formatter<'_>, prefix: &str, packed: NonZeroU64) -> fmt::Result {
    let packed = packed.get();
    let place = (packed & (FIRST - 1)) + 1;
    let generation = (packed & !REGION) >> 32;
    let region = if packed & REGION == 0 { "" } else { "r" };
    write!(f, "{prefix}{place}{region}")?;
    if generation > 1 {
        write!(f, ".{generation}")?;
    }
    Ok(())
}

/// The slot and the generation `packed` holds, unless it is a region's.
pub(super) const fn object(packed: NonZeroU64) -> Option<(u32, u32)> {
    let packed = packed.get();
    if packed & REGION != 0 {
        return None;
    }
    Some((packed as u32, (packed >> 32) as u32))
}

/// Reads what [`write()`] writes behind the prefix, and no other spelling of it.
pub(super) fn read(text: &str, regions: bool) -> Option<NonZeroU64> {
    let (place, generation) = match text.split_once('.') {
        Some((place, generation)) => (
            place,
            canonical_decimal::<u32>(generation).filter(|&generation| generation > 1)?,
        ),
        None => (text, 1),
    };
    let (place, region) = match place.strip_suffix('r') {
        Some(place) => (place, REGION),
        None => (place, 0),
    };
    let slot = u32::try_from(canonical_decimal::<u64>(place)?.checked_sub(1)?).ok()?;
    let generation = u64::from(generation) << 32;
    if generation & REGION != 0 {
        return None;
    }
    admitted(region | generation | u64::from(slot), regions)
}

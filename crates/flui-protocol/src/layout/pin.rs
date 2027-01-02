//! The boxes of a window's elements at one frame, kept to be compared with those of a later one
//! (ADR-0589), and what moved between the two.
//!
//! Two pins are equal where every element has the same box, role, identifier and kept name: no element is
//! matched with another for that, so one that moved never passes. Where they are not, a list of new boxes would say one padding
//! once for each element below it. So the places are taken apart first: each element's from the sibling it
//! stood after, the same two elements in both frames, or from the edge of what holds it. Places that
//! changed alike are one [`LayoutShift`].
//!
//! ```text
//! 5 differing elements in a window of 7
//!   down from the one above +4 (8 -> 12): button "Email", button "Password", button "Language" and 1 more
//! ```

use std::collections::BTreeMap;
use std::fmt;

use crate::tree::{Rect, Tree};
use crate::wire::Role;

/// The characters of a name a pin keeps: enough to know the element by, on a line a person reads.
const NAME: usize = 40;

/// The characters of an identifier a pin keeps: any one an author writes, and a bound on what is kept.
const IDENTIFIER: usize = 200;

/// The most shifts, and elements of each list, an answer writes; the rest is counted.
const SHOWN: usize = 8;

/// The most elements a shift is written with; the rest is counted.
const NAMED: usize = 3;

/// The most pairs of unlike siblings compared to match those of one container: 16 MiB of lengths. Past it
/// they are matched in order.
const PAIRS: usize = 2048 * 2048;

/// An element of a [`LayoutPin`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PinnedElement {
    /// How many elements hold it.
    pub depth: usize,
    /// What it is.
    pub role: Role,
    /// Its name, the first 40 characters.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub name: Option<String>,
    /// The identifier its author gave it, the first 200 characters.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub identifier: Option<String>,
    /// Its left and top edge, its width and its height, in device pixels of the window's surface.
    pub at: [i64; 4],
}

impl PinnedElement {
    /// Where it starts and ends along `axis`.
    fn span(&self, axis: Axis) -> (i64, i64) {
        let [x, y, width, height] = self.at;
        match axis {
            Axis::Across => (x, x + width),
            Axis::Down => (y, y + height),
        }
    }

    fn size(&self, axis: Axis) -> i64 {
        let (start, end) = self.span(axis);
        end - start
    }
}

impl fmt::Display for PinnedElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.role.name())?;
        if let Some(name) = &self.name {
            write!(f, " {name:?}")?;
        }
        if let Some(identifier) = &self.identifier {
            let cut = identifier.char_indices().nth(NAME).map(|(end, _)| end);
            let shown = &identifier[..cut.unwrap_or(identifier.len())];
            let more = if cut.is_some() { "…" } else { "" };
            write!(f, " [identifier={shown:?}{more}]")?;
        }
        Ok(())
    }
}

/// The elements of a window at one frame, in tree order, each with its box (module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutPin {
    elements: Vec<PinnedElement>,
}

impl LayoutPin {
    /// The elements of `tree` that have a box on the window's surface; what an element without one holds
    /// stands under what holds that element. `None` for a tree that is a part of the window's, and for one
    /// without such a box, as an accessibility interface of the system answers it.
    #[must_use]
    pub fn of(tree: &Tree) -> Option<Self> {
        if tree.truncated {
            return None;
        }
        // The depths in the tree of the kept elements above the one read.
        let mut above: Vec<usize> = Vec::new();
        let mut elements = Vec::new();
        for node in &tree.nodes {
            above.truncate(above.partition_point(|&depth| depth < node.depth()));
            let Some(Rect {
                x,
                y,
                width,
                height,
            }) = node.surface_rect
            else {
                continue;
            };
            let cut = |text: &String| prefix_chars(text, NAME).to_owned();
            elements.push(PinnedElement {
                depth: above.len(),
                role: node.role,
                name: node.name.as_ref().map(cut),
                identifier: node
                    .identifier
                    .as_ref()
                    .or(node.automation_id.as_ref())
                    .map(|identifier| prefix_chars(identifier, IDENTIFIER).to_owned()),
                at: [x.into(), y.into(), width.into(), height.into()],
            });
            above.push(node.depth());
        }
        (!elements.is_empty()).then_some(Self { elements })
    }

    /// The pin these elements were read from; `None` where they are none: one stands deeper than the one
    /// before it can hold, has a box no window has, or there is none.
    #[must_use]
    pub fn from_elements(elements: Vec<PinnedElement>) -> Option<Self> {
        if elements.is_empty() {
            return None;
        }
        let mut most = 0;
        for element in &elements {
            let [x, y, width, height] = element.at;
            let is_box = [x, y].into_iter().all(|edge| i32::try_from(edge).is_ok())
                && [width, height]
                    .into_iter()
                    .all(|side| u32::try_from(side).is_ok());
            if element.depth > most || !is_box {
                return None;
            }
            most = element.depth + 1;
        }
        Some(Self { elements })
    }

    /// The elements, each before what it holds.
    #[must_use]
    pub fn elements(&self) -> &[PinnedElement] {
        &self.elements
    }

    /// What moved from this pin to `later`; `None` where nothing did.
    #[must_use]
    pub fn shifts_to(&self, later: &Self) -> Option<LayoutShifts> {
        (self != later).then(|| Comparison::new(self, later).shifts())
    }
}

/// A direction places are measured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Axis {
    Across,
    Down,
}

impl Axis {
    const fn other(self) -> Self {
        match self {
            Self::Across => Self::Down,
            Self::Down => Self::Across,
        }
    }
}

/// What of an element's box a [`LayoutShift`] changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ShiftedPlace {
    /// How far its left edge is from the left edge of what holds it.
    Left,
    /// How far its top edge is from the top edge of what holds it.
    Top,
    /// How far its left edge is from the right edge of the sibling it stood after.
    After,
    /// How far its top edge is from the bottom edge of the sibling it stood below.
    Below,
    /// Its width.
    Width,
    /// Its height.
    Height,
}

impl ShiftedPlace {
    const fn is_size(self) -> bool {
        matches!(self, Self::Width | Self::Height)
    }

    const fn words(self) -> &'static str {
        match self {
            Self::Left => "right from the edge around",
            Self::Top => "down from the edge around",
            Self::After => "right from the one before",
            Self::Below => "down from the one above",
            Self::Width => "width",
            Self::Height => "height",
        }
    }
}

/// One change of place or size, and every element it is the change of.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LayoutShift {
    /// What changed.
    pub place: ShiftedPlace,
    /// By how many device pixels.
    pub by: i64,
    /// From what to what, where it is the same for all of them.
    pub values: Option<(i64, i64)>,
    /// The elements, as the later frame shows them, in tree order.
    pub elements: Vec<PinnedElement>,
}

impl fmt::Display for LayoutShift {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:+}", self.place.words(), self.by)?;
        if let Some((before, after)) = self.values {
            write!(f, " ({before} -> {after})")?;
        }
        f.write_str(": ")?;
        for (place, element) in self.elements.iter().take(NAMED).enumerate() {
            write!(f, "{}{element}", if place > 0 { ", " } else { "" })?;
        }
        match self.elements.len().saturating_sub(NAMED) {
            0 => Ok(()),
            more => write!(f, " and {more} more"),
        }
    }
}

/// What differs between two pins of a window. Its `Display` is what a person or a model reads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LayoutShifts {
    /// The places and sizes that changed, those that changed alike as one, in the order of their first
    /// element. The size of an element is left out where something it holds is listed here: it grew
    /// with it.
    pub shifts: Vec<LayoutShift>,
    /// The elements read as one another under another name, before and after.
    pub renamed: Vec<(PinnedElement, PinnedElement)>,
    /// The elements only the later frame has; what one holds is not listed again.
    pub appeared: Vec<PinnedElement>,
    /// The elements only the earlier frame has; what one holds is not listed again.
    pub gone: Vec<PinnedElement>,
    /// How many places and sizes changed by one pixel, left out of `shifts` since more than a pixel
    /// changed elsewhere. Most come of rounding a box to whole pixels, and some are what made the larger
    /// change: forty rows each a pixel taller.
    pub by_one_pixel: usize,
    /// How many elements have another box, another name or, in either frame, no match.
    pub differing: usize,
    /// How many elements the later frame has.
    pub of: usize,
}

impl fmt::Display for LayoutShifts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} differing element{} in a window of {}",
            self.differing,
            if self.differing == 1 { "" } else { "s" },
            self.of
        )?;
        listed(f, &self.shifts, "changes", |f, shift| shift.fmt(f))?;
        listed(f, &self.renamed, "renamed", |f, (before, after)| {
            write!(f, "renamed: {before} -> {after}")
        })?;
        listed(f, &self.appeared, "appeared", |f, element| {
            write!(f, "appeared: {element}")
        })?;
        listed(f, &self.gone, "gone", |f, element| {
            write!(f, "gone: {element}")
        })?;
        match self.by_one_pixel {
            0 => Ok(()),
            1 => f.write_str("\n  1 other by one pixel"),
            more => write!(f, "\n  {more} others by one pixel"),
        }
    }
}

/// A line for each of the first [`SHOWN`] `entries`, and how many `more` there are.
fn listed<T>(
    f: &mut fmt::Formatter<'_>,
    entries: &[T],
    more: &str,
    line: impl Fn(&mut fmt::Formatter<'_>, &T) -> fmt::Result,
) -> fmt::Result {
    for entry in entries.iter().take(SHOWN) {
        f.write_str("\n  ")?;
        line(f, entry)?;
    }
    match entries.len().saturating_sub(SHOWN) {
        0 => Ok(()),
        left => write!(f, "\n  and {left} more {more}"),
    }
}

/// One pin with who holds whom.
struct PinTree<'p> {
    elements: &'p [PinnedElement],
    parents: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    roots: Vec<usize>,
    /// What each element is known by: its name, or the first one in it.
    called: Vec<Option<&'p str>>,
}

impl<'p> PinTree<'p> {
    fn new(pin: &'p LayoutPin) -> Self {
        let elements = pin.elements.as_slice();
        let mut parents = Vec::with_capacity(elements.len());
        let mut children = vec![Vec::new(); elements.len()];
        let (mut roots, mut above) = (Vec::new(), Vec::<usize>::new());
        for (id, element) in elements.iter().enumerate() {
            above.truncate(element.depth);
            let parent = above.last().copied();
            parent
                .map_or(&mut roots, |parent| &mut children[parent])
                .push(id);
            parents.push(parent);
            above.push(id);
        }
        let mut called: Vec<Option<&str>> = elements.iter().map(|it| it.name.as_deref()).collect();
        for id in (0..elements.len()).rev() {
            if called[id].is_none() {
                called[id] = children[id].iter().find_map(|&child: &usize| called[child]);
            }
        }
        Self {
            elements,
            parents,
            children,
            roots,
            called,
        }
    }

    fn siblings(&self, id: usize) -> &[usize] {
        self.parents[id].map_or(&self.roots, |parent| &self.children[parent])
    }

    /// The sibling `id` stands after along `axis`: of those that end before it starts, side by side with
    /// it, the one that ends last. Of two without a size in one place the earlier in the tree comes first, so
    /// no two follow each other, and what follows nothing is measured from what holds it.
    fn follows(&self, id: usize, axis: Axis) -> Option<usize> {
        let (start, _) = self.elements[id].span(axis);
        self.siblings(id)
            .iter()
            .copied()
            .filter(|&other| {
                let (first, last) = self.elements[other].span(axis);
                last <= start && (first, other) < (start, id)
            })
            .filter(|&other| self.is_beside(id, other, axis.other()))
            .max_by_key(|&other| (self.elements[other].span(axis).1, std::cmp::Reverse(other)))
    }

    /// Whether the two overlap along `axis` by more than half of the smaller.
    fn is_beside(&self, a: usize, b: usize, axis: Axis) -> bool {
        let (a, b) = (&self.elements[a], &self.elements[b]);
        let ((start, end), (first, last)) = (a.span(axis), b.span(axis));
        2 * (end.min(last) - start.max(first)) > a.size(axis).min(b.size(axis))
    }

    /// How far `id` starts from the end of `after`, or from the start of what holds it.
    fn place(&self, id: usize, after: Option<usize>, axis: Axis) -> i64 {
        let from = match (after, self.parents[id]) {
            (Some(after), _) => self.elements[after].span(axis).1,
            (None, Some(parent)) => self.elements[parent].span(axis).0,
            (None, None) => 0,
        };
        self.elements[id].span(axis).0 - from
    }
}

/// Two pins, and which element of one is which of the other.
struct Comparison<'p> {
    before: PinTree<'p>,
    after: PinTree<'p>,
    /// For each element of `before` its match, and the other way round.
    later: Vec<Option<usize>>,
    earlier: Vec<Option<usize>>,
}

impl<'p> Comparison<'p> {
    fn new(before: &'p LayoutPin, after: &'p LayoutPin) -> Self {
        let mut this = Self {
            later: vec![None; before.elements.len()],
            earlier: vec![None; after.elements.len()],
            before: PinTree::new(before),
            after: PinTree::new(after),
        };
        let mut open = this.matched(&this.before.roots, &this.after.roots);
        while let Some((before, after)) = open.pop() {
            this.later[before] = Some(after);
            this.earlier[after] = Some(before);
            open.extend(this.matched(&this.before.children[before], &this.after.children[after]));
        }
        this
    }

    /// Whether `a` of the earlier frame reads as `b` of the later: one identifier, else one role and one
    /// name, its own or the first in it.
    fn reads_alike(&self, a: usize, b: usize) -> bool {
        let (was, is) = (&self.before.elements[a], &self.after.elements[b]);
        was.role == is.role
            && was.identifier == is.identifier
            && (was.identifier.is_some() || self.before.called[a] == self.after.called[b])
    }

    /// The children of one container matched with those of its match, in order: those that read alike,
    /// then, between two matched ones, those of one role that no identifier tells apart.
    fn matched(&self, before: &[usize], after: &[usize]) -> Vec<(usize, usize)> {
        let alike = |&(&a, &b): &(&usize, &usize)| self.reads_alike(a, b);
        let start = before.iter().zip(after).take_while(alike).count();
        let (mut a, mut b) = (&before[start..], &after[start..]);
        let end = a.iter().rev().zip(b.iter().rev()).take_while(alike).count();
        a = &a[..a.len() - end];
        b = &b[..b.len() - end];
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        let same = if a.len().saturating_mul(b.len()) > PAIRS {
            Vec::new()
        } else {
            longest_common(a, b, |a, b| alike(&(a, b)))
        };
        let (mut from, mut to) = (0, 0);
        for (next_from, next_to) in same.into_iter().chain([(a.len(), b.len())]) {
            pairs.extend(self.renamed(&a[from..next_from], &b[to..next_to]));
            if let (Some(&a), Some(&b)) = (a.get(next_from), b.get(next_to)) {
                pairs.push((a, b));
            }
            (from, to) = (next_from + 1, next_to + 1);
        }
        let ends = before.len() - end;
        let later_ends = after.len() - end;
        pairs.extend(
            before
                .iter()
                .copied()
                .zip(after.iter().copied())
                .take(start),
        );
        pairs.extend(
            before[ends..]
                .iter()
                .copied()
                .zip(after[later_ends..].iter().copied()),
        );
        pairs
    }

    /// Of siblings that do not read alike, each of the first with the next of the second it may be.
    fn renamed(&self, before: &[usize], after: &[usize]) -> Vec<(usize, usize)> {
        let mut rest = after.iter().copied();
        let may_be = |a: usize, b: usize| {
            let (a, b) = (&self.before.elements[a], &self.after.elements[b]);
            a.role == b.role && a.identifier == b.identifier
        };
        before
            .iter()
            .filter_map(|&a| {
                let found = rest.clone().position(|b| may_be(a, b))?;
                rest.nth(found).map(|b| (a, b))
            })
            .collect()
    }

    /// The height and width of `before`, and of `after`, which it is now.
    fn resized(&self, before: usize, after: usize) -> [(ShiftedPlace, i64, i64); 2] {
        [
            (ShiftedPlace::Height, Axis::Down),
            (ShiftedPlace::Width, Axis::Across),
        ]
        .map(|(place, axis)| {
            let was = self.before.elements[before].size(axis);
            (place, was, self.after.elements[after].size(axis))
        })
    }

    /// How far the place of `before`, which is `after` now, changed along `axis`: measured from the same
    /// element in both frames. `None` where that one is gone or another has come between, which is
    /// listed itself.
    fn moved(&self, before: usize, after: usize, axis: Axis) -> Option<(ShiftedPlace, i64, i64)> {
        let from = self.before.follows(before, axis);
        let to = match from {
            Some(from) => Some(self.later[from]?),
            None => None,
        };
        if (self.after.follows(after, axis)).is_some_and(|now| self.earlier[now].is_none()) {
            return None;
        }
        let place = match (from, axis) {
            (None, Axis::Across) => ShiftedPlace::Left,
            (None, Axis::Down) => ShiftedPlace::Top,
            (Some(_), Axis::Across) => ShiftedPlace::After,
            (Some(_), Axis::Down) => ShiftedPlace::Below,
        };
        Some((
            place,
            self.before.place(before, from, axis),
            self.after.place(after, to, axis),
        ))
    }

    fn shifts(&self) -> LayoutShifts {
        let unmatched = |held: &PinTree<'_>, matches: &[Option<usize>]| -> Vec<PinnedElement> {
            (0..matches.len())
                .filter(|&id| matches[id].is_none())
                .filter(|&id| held.parents[id].is_none_or(|parent| matches[parent].is_some()))
                .map(|id| held.elements[id].clone())
                .collect()
        };
        let pairs = || {
            (self.earlier.iter().enumerate())
                .filter_map(|(after, before)| Some(((*before)?, after)))
        };
        let mut changes: Vec<(usize, ShiftedPlace, i64, i64)> = Vec::new();
        // Whether something an element of `after` holds is listed.
        let mut holds_a_change = vec![false; self.after.elements.len()];
        for (after, before) in self.earlier.iter().enumerate() {
            if before.is_none() {
                self.tell(after, &mut holds_a_change);
            }
        }
        for (before, later) in self.later.iter().enumerate() {
            if later.is_none()
                && let Some(parent) = self.before.parents[before].and_then(|id| self.later[id])
            {
                holds_a_change[parent] = true;
                self.tell(parent, &mut holds_a_change);
            }
        }
        let differs = |&(_, was, is): &(ShiftedPlace, i64, i64)| was != is;
        let is_rounding = |&(_, was, is): &(ShiftedPlace, i64, i64)| (is - was).abs() == 1;
        let boxes: Vec<(usize, BoxChanges)> = pairs()
            .map(|(before, after)| {
                let mut changed = BoxChanges::new();
                for item in self.resized(before, after) {
                    if differs(&item) {
                        changed.push(item);
                    }
                }
                for axis in [Axis::Down, Axis::Across] {
                    if let Some(item) = self.moved(before, after, axis)
                        && differs(&item)
                    {
                        changed.push(item);
                    }
                }
                (after, changed)
            })
            .collect();
        let has_more = boxes
            .iter()
            .any(|(_, changed)| !changed.as_slice().iter().all(is_rounding));
        let mut by_one_pixel = 0;
        // From the end, what an element holds is met before it.
        for (after, mut changed) in boxes.into_iter().rev() {
            // A window has the size it was given.
            if holds_a_change[after] && self.after.parents[after].is_some() {
                changed.retain(|(place, ..)| !place.is_size());
            }
            if has_more {
                let all = changed.len();
                changed.retain(|change| !is_rounding(change));
                by_one_pixel += all - changed.len();
            }
            if !changed.is_empty() {
                self.tell(after, &mut holds_a_change);
            }
            changes.extend(
                changed
                    .as_slice()
                    .iter()
                    .copied()
                    .map(|(place, was, is)| (after, place, was, is)),
            );
        }
        changes.reverse();

        let (appeared, gone) = (
            unmatched(&self.after, &self.earlier),
            unmatched(&self.before, &self.later),
        );
        let is_renamed = |&(before, after): &(usize, usize)| {
            self.before.elements[before].name != self.after.elements[after].name
        };
        let kept = pairs()
            .filter(|&(before, after)| self.before.elements[before] == self.after.elements[after])
            .count();
        let lost = self.later.iter().filter(|later| later.is_none()).count();
        LayoutShifts {
            by_one_pixel,
            shifts: self.grouped(&changes),
            renamed: (pairs().filter(is_renamed))
                .map(|(before, after)| {
                    let named = (&self.before.elements[before], &self.after.elements[after]);
                    (named.0.clone(), named.1.clone())
                })
                .collect(),
            appeared,
            differing: self.after.elements.len() - kept + lost,
            gone,
            of: self.after.elements.len(),
        }
    }

    /// Marks what holds the element `after` as holding a change.
    fn tell(&self, after: usize, holds_a_change: &mut [bool]) {
        let mut above = self.after.parents[after];
        while let Some(id) = above.filter(|&id| !holds_a_change[id]) {
            holds_a_change[id] = true;
            above = self.after.parents[id];
        }
    }

    /// The changes of one place by one amount as one.
    fn grouped(&self, changes: &[(usize, ShiftedPlace, i64, i64)]) -> Vec<LayoutShift> {
        let mut shifts: Vec<LayoutShift> = Vec::new();
        let mut known: BTreeMap<(ShiftedPlace, i64), usize> = BTreeMap::new();
        for &(after, place, was, is) in changes {
            let by = is - was;
            let shift = *known.entry((place, by)).or_insert_with(|| {
                shifts.push(LayoutShift {
                    place,
                    by,
                    values: Some((was, is)),
                    elements: Vec::new(),
                });
                shifts.len() - 1
            });
            let shift = &mut shifts[shift];
            shift.values = shift.values.filter(|&values| values == (was, is));
            shift.elements.push(self.after.elements[after].clone());
        }
        shifts
    }
}

/// The places in `a` and `b` of their longest common subsequence under `alike`.
fn longest_common(
    a: &[usize],
    b: &[usize],
    alike: impl Fn(&usize, &usize) -> bool,
) -> Vec<(usize, usize)> {
    let width = b.len() + 1;
    // The length of the longest one of `a[i..]` and `b[j..]`.
    let mut longest = vec![0_u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            longest[i * width + j] = if alike(&a[i], &b[j]) {
                longest[(i + 1) * width + j + 1] + 1
            } else {
                longest[(i + 1) * width + j].max(longest[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut found) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        if alike(&a[i], &b[j]) {
            found.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if longest[(i + 1) * width + j] >= longest[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found
}

/// Prefix of `text` up to `max_chars` Unicode scalar values, sliced without intermediate
/// allocation.
fn prefix_chars(text: &str, max_chars: usize) -> &str {
    if text.len() <= max_chars {
        return text;
    }
    text.char_indices()
        .nth(max_chars)
        .map_or(text, |(end, _)| &text[..end])
}

/// Stack buffer holding up to the four box changes (`Height`, `Width`, vertical move, horizontal
/// move) of one matched element pair.
#[derive(Clone, Copy)]
struct BoxChanges {
    items: [(ShiftedPlace, i64, i64); 4],
    len: u8,
}

impl BoxChanges {
    const fn new() -> Self {
        Self {
            items: [(ShiftedPlace::Left, 0, 0); 4],
            len: 0,
        }
    }

    fn push(&mut self, item: (ShiftedPlace, i64, i64)) {
        let index = usize::from(self.len);
        self.items[index] = item;
        self.len += 1;
    }

    fn len(&self) -> usize {
        usize::from(self.len)
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn as_slice(&self) -> &[(ShiftedPlace, i64, i64)] {
        &self.items[..usize::from(self.len)]
    }

    fn retain(&mut self, mut keep: impl FnMut(&(ShiftedPlace, i64, i64)) -> bool) {
        let mut write = 0_usize;
        for read in 0..usize::from(self.len) {
            let item = self.items[read];
            if keep(&item) {
                self.items[write] = item;
                write += 1;
            }
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "capacity is 4, so write <= 4 fits in u8"
        )]
        {
            self.len = write as u8;
        }
    }
}

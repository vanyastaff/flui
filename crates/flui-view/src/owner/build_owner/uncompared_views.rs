//! Which views a build pass rebuilt because nothing could compare them, kept in debug builds for
//! the warning at the end of a pass that rebuilt many (ADR-0454). A release build keeps the count
//! alone.

/// A pass that rebuilt at least this many views no comparison could skip is reported.
pub(super) const WARN_AT: u64 = 64;

/// Distinct (view, field) pairs a pass tracks, and view types an owner names. Both tables are
/// reserved at this size on first use and never grow, so an owner asks the heap twice at most.
const KINDS: usize = 16;

/// One view type and the field that left it uncompared, with how many rebuilds it took.
#[derive(Debug, Clone, Copy)]
struct Kind {
    view: &'static str,
    field: Option<&'static str>,
    rebuilds: u64,
}

/// The uncompared rebuilds of one pass by view type and field.
///
/// The table holds [`KINDS`] pairs. A pair that finds it full takes the place of the pair with
/// the fewest rebuilds and starts from that count plus one (Metwally, Agrawal and El Abbadi's
/// space-saving count), so a pair that rebuilt more than a sixteenth of the pass is always in the
/// table, and its count is over by at most the count it took over.
#[derive(Debug, Default)]
pub(super) struct UncomparedViews {
    kinds: Vec<Kind>,
    /// View types already named in a warning: each is named once per owner, so a list that
    /// rebuilds every frame does not repeat it.
    warned: Vec<&'static str>,
}

impl UncomparedViews {
    /// One more rebuild of `view` that `field` left uncompared.
    pub(super) fn note(&mut self, view: &'static str, field: Option<&'static str>) {
        if let Some(kind) = self
            .kinds
            .iter_mut()
            .find(|kind| kind.view == view && kind.field == field)
        {
            kind.rebuilds = kind.rebuilds.saturating_add(1);
            return;
        }
        if self.kinds.len() < KINDS {
            if self.kinds.capacity() == 0 {
                self.kinds.reserve_exact(KINDS);
            }
            self.kinds.push(Kind {
                view,
                field,
                rebuilds: 1,
            });
        } else if let Some(fewest) = self.kinds.iter_mut().min_by_key(|kind| kind.rebuilds) {
            *fewest = Kind {
                view,
                field,
                rebuilds: fewest.rebuilds.saturating_add(1),
            };
        }
    }

    /// The view types a warning has named, in the order they were named.
    #[cfg(test)]
    pub(super) fn named(&self) -> &[&'static str] {
        &self.warned
    }

    /// End the pass that rebuilt `rebuilds` uncompared views and forget it: the warning to give
    /// when they reach [`WARN_AT`], naming the most frequent view type no earlier warning named.
    /// The caller gives it once the table is released.
    #[must_use]
    pub(super) fn finish_pass(&mut self, rebuilds: u64) -> Option<UncomparedWarning> {
        // Each view type's rebuilds over all its fields, and the field that took most of them.
        let view_total = |view: &str| -> u64 {
            self.kinds
                .iter()
                .filter(|kind| kind.view == view)
                .map(|kind| kind.rebuilds)
                .fold(0, u64::saturating_add)
        };
        let most = self
            .kinds
            .iter()
            .filter(|kind| !self.warned.contains(&kind.view))
            .max_by_key(|kind| (view_total(kind.view), kind.rebuilds))
            .map(|kind| Kind {
                rebuilds: view_total(kind.view),
                ..*kind
            });
        self.kinds.clear();
        let most = most?;
        if rebuilds < WARN_AT || self.warned.len() >= KINDS {
            return None;
        }
        if self.warned.capacity() == 0 {
            self.warned.reserve_exact(KINDS);
        }
        self.warned.push(most.view);
        Some(UncomparedWarning { rebuilds, most })
    }
}

/// A pass that rebuilt many views no comparison could skip, the view type it rebuilt most with
/// its rebuilds over every field, and the field that took most of them. Past a full table the
/// counts are an upper estimate.
#[derive(Debug)]
pub(super) struct UncomparedWarning {
    rebuilds: u64,
    most: Kind,
}

impl UncomparedWarning {
    /// Give the warning to the `tracing` subscriber.
    pub(super) fn emit(self) {
        tracing::warn!(
            target: "flui_view::rebuild",
            rebuilds = self.rebuilds,
            view = self.most.view,
            field = self.most.field.unwrap_or("(no comparison)"),
            of_them = self.most.rebuilds,
            "a build pass rebuilt views no comparison could skip; give the view's field a \
             `ViewValue` or the view a `PartialEq` (ADR-0454)",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note_times(views: &mut UncomparedViews, view: &'static str, times: u64) {
        for _ in 0..times {
            views.note(view, Some("on_tap"));
        }
    }

    #[test]
    fn a_pass_with_many_uncompared_rebuilds_names_its_most_frequent_view_once() {
        let mut views = UncomparedViews::default();
        note_times(&mut views, "Row", 3);
        views.note("Cell", None);
        let warning = views
            .finish_pass(WARN_AT)
            .expect("a pass at the threshold warns");
        assert_eq!(
            (warning.most.view, warning.most.field, warning.most.rebuilds),
            ("Row", Some("on_tap"), 3)
        );

        note_times(&mut views, "Row", 5);
        views.note("Cell", None);
        let next = views
            .finish_pass(WARN_AT)
            .expect("the most frequent type not yet named");
        assert_eq!(next.most.view, "Cell", "a named type does not hide another");

        note_times(&mut views, "Card", 2);
        assert!(
            views.finish_pass(WARN_AT - 1).is_none(),
            "a pass below the threshold"
        );
        assert!(
            views.finish_pass(WARN_AT).is_none(),
            "a pass that noted nothing"
        );
        note_times(&mut views, "Row", 2);
        assert!(
            views.finish_pass(WARN_AT).is_none(),
            "a pass of types already named"
        );
    }

    /// Names that live as long as the test binary, for more kinds than the table holds.
    const NAMES: [&str; KINDS + 2] = [
        "V0", "V1", "V2", "V3", "V4", "V5", "V6", "V7", "V8", "V9", "V10", "V11", "V12", "V13",
        "V14", "V15", "V16", "V17",
    ];

    #[test]
    fn a_frequent_view_that_arrives_after_the_table_is_full_is_named() {
        let mut views = UncomparedViews::default();
        for name in &NAMES[..KINDS] {
            note_times(&mut views, name, 2);
        }
        note_times(&mut views, "Late", 100);
        assert_eq!(views.kinds.len(), KINDS, "the table does not grow");
        let warning = views
            .finish_pass(WARN_AT)
            .expect("a pass over the threshold");
        assert_eq!(warning.most.view, "Late");
        assert!(warning.most.rebuilds >= 100);
    }

    #[test]
    fn an_owner_names_a_bounded_number_of_view_types() {
        let mut views = UncomparedViews::default();
        for name in &NAMES {
            views.note(name, None);
            let _ = views.finish_pass(WARN_AT);
        }
        assert_eq!(views.warned.len(), KINDS);
        assert_eq!(views.warned, NAMES[..KINDS]);
    }

    #[test]
    fn a_view_type_is_weighed_by_its_rebuilds_over_every_field() {
        let mut views = UncomparedViews::default();
        for _ in 0..40 {
            views.note("Row", Some("on_tap"));
            views.note("Row", Some("on_drag"));
        }
        for _ in 0..50 {
            views.note("Cell", None);
        }
        let warning = views
            .finish_pass(WARN_AT)
            .expect("a pass over the threshold");
        assert_eq!((warning.most.view, warning.most.rebuilds), ("Row", 80));
    }

    #[test]
    fn the_tables_do_not_grow_past_their_first_reservation() {
        let mut views = UncomparedViews::default();
        views.note(NAMES[0], None);
        let kinds = views.kinds.capacity();
        assert!(kinds >= KINDS);
        for name in &NAMES {
            note_times(&mut views, name, 3);
        }
        assert_eq!(
            views.kinds.capacity(),
            kinds,
            "a full table replaces, not grows"
        );
        let _ = views.finish_pass(WARN_AT);
        let warned = views.warned.capacity();
        assert!(warned >= KINDS);
        for name in &NAMES {
            views.note(name, None);
            let _ = views.finish_pass(WARN_AT);
        }
        assert_eq!(views.warned.capacity(), warned);
    }
}

//! Which views a build pass rebuilt because nothing could compare them, kept in debug builds for
//! the warning at the end of a pass that rebuilt many (ADR-0454). A release build keeps the count
//! alone.

/// A pass that rebuilt at least this many views no comparison could skip is reported.
pub(super) const WARN_AT: u64 = 64;

/// Distinct (view, field) pairs a pass remembers; a pass that rebuilds more kinds counts the
/// rest in the total alone. The table never grows past it, so a pass asks the heap at most once.
const KINDS: usize = 16;

/// One view type and the field that left it uncompared, with how many rebuilds it took.
#[derive(Debug, Clone, Copy)]
struct Kind {
    view: &'static str,
    field: Option<&'static str>,
    rebuilds: u64,
}

/// The uncompared rebuilds of one pass by view type and field.
#[derive(Debug, Default)]
pub(super) struct UncomparedViews {
    kinds: Vec<Kind>,
    /// View types already named in a warning: each is named once per owner, so a list that
    /// rebuilds every frame does not repeat it. Bounded like `kinds`.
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
        } else if self.kinds.len() < KINDS {
            if self.kinds.capacity() == 0 {
                self.kinds.reserve_exact(KINDS);
            }
            self.kinds.push(Kind {
                view,
                field,
                rebuilds: 1,
            });
        }
    }

    /// End the pass that rebuilt `rebuilds` uncompared views and forget it: the warning to give
    /// when they reach [`WARN_AT`] and the most frequent view type has not been named before.
    /// The caller gives it once the table is released, since a subscriber is user code.
    #[must_use]
    pub(super) fn finish_pass(&mut self, rebuilds: u64) -> Option<UncomparedWarning> {
        let most = self.kinds.iter().max_by_key(|kind| kind.rebuilds).copied();
        self.kinds.clear();
        let most = most?;
        if rebuilds < WARN_AT || self.warned.contains(&most.view) || self.warned.len() >= KINDS {
            return None;
        }
        self.warned.push(most.view);
        Some(UncomparedWarning { rebuilds, most })
    }
}

/// A pass that rebuilt many views no comparison could skip, and the view type it rebuilt most.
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

    #[test]
    fn a_pass_with_many_uncompared_rebuilds_names_its_most_frequent_view_once() {
        let mut views = UncomparedViews::default();
        for _ in 0..3 {
            views.note("Row", Some("on_tap"));
        }
        views.note("Cell", None);
        let warning = views
            .finish_pass(WARN_AT)
            .expect("a pass at the threshold warns");
        assert_eq!(
            (warning.most.view, warning.most.field, warning.most.rebuilds),
            ("Row", Some("on_tap"), 3)
        );

        views.note("Row", Some("on_tap"));
        assert!(
            views.finish_pass(WARN_AT).is_none(),
            "a view type already named"
        );
        views.note("Cell", None);
        assert!(
            views.finish_pass(WARN_AT - 1).is_none(),
            "a pass below the threshold"
        );
        assert!(
            views.finish_pass(WARN_AT).is_none(),
            "a pass that noted nothing"
        );
    }

    #[test]
    fn the_table_holds_a_bounded_number_of_kinds() {
        let names: Vec<String> = (0..KINDS + 4).map(|index| format!("View{index}")).collect();
        let mut views = UncomparedViews::default();
        for name in &names {
            let name: &'static str = Box::leak(name.clone().into_boxed_str());
            views.note(name, None);
        }
        assert_eq!(views.kinds.len(), KINDS);
        assert_eq!(views.kinds.capacity(), KINDS);
    }
}

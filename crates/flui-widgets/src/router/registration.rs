//! What an [`Outlet`](super::Outlet) and a [`Branches`](super::Branches)
//! share: finding the run of the shell they are mounted in, and holding or
//! waiting for it (ADR-0443 §2, §4).

use std::any::type_name;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_view::BuildContextExt;
use flui_view::prelude::*;

use super::routable::Routable;
use super::run::{OutletParts, OutletRefusal, RunLevel, RunScope};

/// The run a widget shows or waits for.
pub(super) struct Registration<C: Routable> {
    /// The widget's name, for a report.
    widget: &'static str,
    parts: Rc<OutletParts<C>>,
    level: Option<Rc<dyn RunLevel<C>>>,
    /// Whether the widget has reported that it shows nothing.
    reported: Cell<bool>,
}

impl<C: Routable> Registration<C> {
    pub(super) fn new(widget: &'static str, parts: OutletParts<C>) -> Self {
        Self {
            widget,
            parts: Rc::new(parts),
            level: None,
            reported: Cell::new(false),
        }
    }

    pub(super) fn parts(&self) -> &OutletParts<C> {
        &self.parts
    }

    pub(super) fn is_registered(&self) -> bool {
        self.level.is_some()
    }

    /// The run, held or waited for.
    pub(super) fn level(&self) -> Option<&Rc<dyn RunLevel<C>>> {
        self.level.as_ref()
    }

    /// The run, while the widget holds it.
    pub(super) fn held(&self) -> Option<&Rc<dyn RunLevel<C>>> {
        self.level.as_ref().filter(|run| run.holds(&self.parts))
    }

    /// Leave the run, or the wait for it.
    pub(super) fn leave(&mut self) {
        if let Some(level) = self.level.take() {
            level.unregister(&self.parts);
        }
    }

    /// Register for the run the nearest `RunScope` names, after leaving the
    /// one the widget was registered for when the scope changed.
    pub(super) fn attach(&mut self, ctx: &dyn LifecycleContext) {
        let scope = ctx.depend_on::<RunScope, _>(|scope| Rc::clone(&scope.data));
        let Some(scope) = scope else {
            self.leave();
            self.report(format_args!(
                "`{}<{}>` is mounted under no shell of a Router's run, and shows nothing",
                self.widget,
                type_name::<C>()
            ));
            return;
        };
        // The level is an `Rc<dyn RunLevel<C>>` only for a run of child type
        // `C`, so the downcast alone decides; the scope's type names serve
        // the report.
        let level = scope.level.downcast_ref::<Rc<dyn RunLevel<C>>>().cloned();
        // The run is asked, not compared by key: the runs of two Routers may
        // have equal keys.
        if self.is_registered() && level.as_ref().is_some_and(|run| run.knows(&self.parts)) {
            return;
        }
        self.leave();
        let Some(level) = level else {
            scope.mismatched.set(true);
            self.report(format_args!(
                "`{}<{}>` is mounted under a run of `{}` (variant `{}`), and shows nothing",
                self.widget,
                type_name::<C>(),
                scope.child_name,
                scope.variant
            ));
            return;
        };
        // Recorded before the run places anything: a page's code that panics
        // in it leaves a widget that still hands the run back. Waiting
        // counts as registered, since the run hands itself to this widget
        // when the one that shows it leaves.
        self.level = Some(Rc::clone(&level));
        match level.register(&self.parts, ctx.rebuild_handle()) {
            Ok(()) => {}
            Err(OutletRefusal::Waiting) => {
                tracing::debug!(
                    widget = self.widget,
                    child = type_name::<C>(),
                    variant = scope.variant,
                    "another widget shows this run; this one shows nothing until that one leaves"
                );
            }
            Err(OutletRefusal::NoRun) => self.level = None,
        }
    }

    /// Report once why the widget shows nothing.
    fn report(&self, reason: fmt::Arguments<'_>) {
        if self.reported.replace(true) {
            return;
        }
        tracing::error!(widget = self.widget, child = type_name::<C>(), "{reason}");
    }
}

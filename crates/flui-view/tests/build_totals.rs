//! What a build owner's tree mounted and unmounted: the frame report's counts, and the running
//! totals that keep every build pass of a frame.

use flui_rendering::layout::Mounted;
use std::cell::Cell;
use std::rc::Rc;

use flui_objects::{RenderFlex, RenderSizedBox};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, BuildTotals, FrameBuildReport, WidgetsBinding};
use flui_view::element::ElementKind;
use flui_view::{
    BoxedView, BuildContext, IntoView, RenderObjectContext, RenderView, StatelessView, View,
    ViewExt as _,
};

/// Stacks its children top to bottom.
#[derive(Clone)]
struct Column {
    children: Vec<BoxedView>,
}

impl RenderView for Column {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderFlex>;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        Mounted::new(RenderFlex::column())
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.iter().for_each(visitor);
    }
}

impl View for Column {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A leaf box of one kind; a leaf of the other kind in its slot replaces it.
macro_rules! leaf {
    ($($name:ident),*) => {$(
        #[derive(Clone)]
        struct $name;

        impl RenderView for $name {
            type Protocol = BoxProtocol;
            type RenderObject = RenderSizedBox;

            fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
                RenderSizedBox::fixed(10.0, 10.0)
            }

            fn update_render_object(
                &self,
                _ctx: &RenderObjectContext<'_>,
                _render_object: &mut Self::RenderObject,
            ) -> RenderUpdateImpact {
                RenderUpdateImpact::NONE
            }
        }

        impl View for $name {
            fn create_element(self: Rc<Self>) -> ElementKind {
                ElementKind::render_variable(self)
            }
        }
    )*};
}

leaf!(Old, New);

/// A column of three [`Old`] leaves, or of three [`New`] ones once `swapped` is set.
#[derive(Clone, StatelessView)]
struct Swap {
    swapped: Rc<Cell<bool>>,
}

impl StatelessView for Swap {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let children = if self.swapped.get() {
            vec![New.boxed(), New.boxed(), New.boxed()]
        } else {
            vec![Old.boxed(), Old.boxed(), Old.boxed()]
        };
        Column { children }
    }
}

/// A binding with a pipeline, its root a [`Swap`] presented once, and the flag that swaps it.
fn mounted() -> (WidgetsBinding, Rc<Cell<bool>>) {
    let binding = WidgetsBinding::new();
    binding.set_pipeline_owner(PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    )));
    let swapped = Rc::new(Cell::new(false));
    binding
        .attach_root_widget(&Swap {
            swapped: swapped.clone(),
        })
        .expect("a fresh binding takes a root");
    binding.draw_frame();
    (binding, swapped)
}

/// The mounts and unmounts between `before` and now.
fn mounts_since(binding: &WidgetsBinding, before: &BuildTotals) -> (usize, usize) {
    let mut report = FrameBuildReport::default();
    binding
        .with_build_owner(BuildOwner::build_totals)
        .report_since_into(before, &mut report);
    (report.elements_mounted, report.elements_unmounted)
}

/// A frame that replaces three children with three others mounts three elements and unmounts
/// three, in the frame's report and in the owner's totals, and its mount of the tree counted
/// every element it made.
///
/// Fails if the tree's slab does not count a node it inserts or removes, or counts one twice.
#[test]
fn replacing_three_children_with_three_others_mounts_three_and_unmounts_three() {
    let (binding, swapped) = mounted();
    let mount = binding.with_build_owner(BuildOwner::last_frame_build_report);
    assert_eq!(
        (mount.elements_mounted, mount.elements_unmounted),
        (5, 0),
        "the root, its column and three leaves"
    );

    let before = binding.with_build_owner(BuildOwner::build_totals);
    swapped.set(true);
    binding.schedule_root_rebuild();
    binding.draw_frame();
    let report = binding.with_build_owner(BuildOwner::last_frame_build_report);
    assert_eq!((report.elements_mounted, report.elements_unmounted), (3, 3));
    assert_eq!(mounts_since(&binding, &before), (3, 3));
}

/// A frame whose second build pass follows the replacement keeps the replacement's mounts in
/// the owner's totals, though the report of the frame starts again with the second pass. The
/// runtime runs that pass (`WidgetsBinding::rebuild_within_frame`) when focus leaves a node the
/// first pass removed.
///
/// Fails if the totals are kept per pass, so the second pass drops what the first built or
/// mounted.
#[test]
fn a_second_build_pass_keeps_the_first_pass_mounts_in_the_totals() {
    let (binding, swapped) = mounted();
    let before = binding.with_build_owner(BuildOwner::build_totals);
    swapped.set(true);
    binding.schedule_root_rebuild();
    binding.draw_frame();
    let first_pass = binding.with_build_owner(BuildOwner::last_frame_build_report);
    binding.schedule_root_rebuild();
    binding.rebuild_within_frame();

    let second_pass = binding.with_build_owner(BuildOwner::last_frame_build_report);
    assert!(
        second_pass.builds_run > 0,
        "the second pass built: {second_pass:?}"
    );
    assert_eq!(
        (second_pass.elements_mounted, second_pass.elements_unmounted),
        (0, 0),
        "the second pass replaced nothing"
    );
    assert_eq!(mounts_since(&binding, &before), (3, 3));
    let mut both = FrameBuildReport::default();
    binding
        .with_build_owner(BuildOwner::build_totals)
        .report_since_into(&before, &mut both);
    assert_eq!(
        (both.elements_built, both.builds_run),
        (
            first_pass.elements_built + second_pass.elements_built,
            first_pass.builds_run + second_pass.builds_run,
        ),
        "the totals hold the builds of both passes: {first_pass:?} then {second_pass:?}"
    );
    assert!(
        !first_pass.by_reason.is_empty() && !second_pass.by_reason.is_empty(),
        "both passes name their causes"
    );
    for &(reason, _) in first_pass.by_reason.iter().chain(&second_pass.by_reason) {
        assert_eq!(
            both.count(reason),
            first_pass.count(reason) + second_pass.count(reason),
            "the builds for {reason:?} in both passes"
        );
        assert!(
            both.by_reason.iter().any(|&(listed, _)| listed == reason),
            "the report of both passes lists {reason:?}: {both:?}"
        );
    }
}

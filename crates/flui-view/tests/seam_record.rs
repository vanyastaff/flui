//! The `Build` record (ADR-0406 §1), as `flui_view::testing::seam::build` prints it.

use std::fmt;
use std::rc::Rc;

use flui_foundation::ValueKey;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_view::__runtime::WidgetsBinding;
use flui_view::ErrorView;
use flui_view::prelude::*;
use flui_view::testing::seam;

/// A key value whose `Debug` gives up.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Unprintable;

impl fmt::Debug for Unprintable {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        panic!("a key that cannot be printed")
    }
}

/// A view over one keyed child.
#[derive(Clone, StatelessView)]
struct Outer {
    unprintable: bool,
}

impl StatelessView for Outer {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.unprintable {
            Keyed {
                key: ValueKey::new(Unprintable),
            }
            .into_view()
            .boxed()
        } else {
            Keyed {
                key: ValueKey::new(7_u32),
            }
            .into_view()
            .boxed()
        }
    }
}

#[derive(Clone, StatelessView)]
struct Keyed<K: Clone + fmt::Debug + PartialEq + Eq + std::hash::Hash + 'static> {
    #[view(key)]
    key: ValueKey<K>,
}

impl<K: Clone + fmt::Debug + PartialEq + Eq + std::hash::Hash + 'static> StatelessView
    for Keyed<K>
{
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        ErrorView::new("a leaf")
    }
}

/// The `Build` record of a binding that mounted `root` and drew a frame.
fn build_record(root: &Outer) -> String {
    let binding = Rc::new(WidgetsBinding::new());
    binding.set_pipeline_owner(PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    )));
    binding
        .attach_root_widget(root)
        .expect("a fresh binding attaches");
    binding.draw_frame();
    binding.with_element_tree(seam::build)
}

/// The `Build` record prints each element by the type of its view, with its type arguments, a
/// line an element under its parent, and nothing else the tree knows of it: no key, no
/// lifecycle and no flag. An element whose key cannot be printed keeps its line and says it
/// failed, without the panic's message, which may print the key; the elements under it are
/// still written.
///
/// Fails if a fact of an element reaches the record, or if a key's `Debug` that panics takes
/// the record with it.
#[test]
fn the_build_record_names_each_element_by_its_view() {
    assert_eq!(
        build_record(&Outer { unprintable: false }),
        "RootRenderView\n  Outer\n    Keyed<u32>\n      ErrorView\n"
    );
    assert_eq!(
        build_record(&Outer { unprintable: true }),
        concat!(
            "RootRenderView\n",
            "  Outer\n",
            "    Keyed<view_it::seam_record::Unprintable>  inspect_failed\n",
            "      ErrorView\n",
        )
    );
}

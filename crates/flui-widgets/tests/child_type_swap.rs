//! A component whose built child changes TYPE across a rebuild replaces a
//! render object rather than updating one — and the replacement must be laid
//! out in the same frame it is mounted in.
//!
//! This used to be covered only incidentally, through `Image`: its async
//! dispatch wrapped the leaf in a combinator while a load was in flight and
//! built a bare leaf once the decode was cached, so a provider swap changed
//! the child's type. That reproducer found a real failure — the replacement
//! mounted but never received a layout pass, so a geometry query panicked
//! with "render node should have box geometry after layout". `Image` no
//! longer changes its child's type, which is exactly why the scenario is
//! written here directly: coverage that survives only as a side effect of an
//! unrelated widget's internals is coverage that disappears without notice.
//!
//! Both positions matter and neither subsumes the other:
//!
//! - At the **pipeline root**, where the tester mounts the view, the replacement also re-roots
//!   the pipeline: the window has to re-establish its render root and the root constraints for
//!   an identity that changed under it.
//! - **Below the root**, the parent sizes itself from the child it just laid
//!   out, so a child left without committed geometry cannot produce the
//!   expected parent size. A root-only test could not tell a real fix from
//!   the scenario quietly ceasing to replace the root render object.

use flui_foundation::geometry::Size;
use flui_objects::{RenderConstrainedBox, RenderPadding};
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_widgets::prelude::{BuildContext, IntoView, StatelessView};
use flui_widgets::{Padding, SizedBox};

/// Builds either a wrapped box (`Padding` over `SizedBox` — two render
/// objects) or a bare one (`SizedBox` alone), so a rebuild that flips
/// `wrapped` changes the built child's concrete type. Under loose constraints both forms
/// shrink-wrap, so a parent's size tells the forms apart.
#[derive(Clone, Debug, StatelessView)]
struct Swapper {
    wrapped: bool,
}

impl StatelessView for Swapper {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        use flui_view::ViewExt;
        if self.wrapped {
            Padding::all(3.0).child(SizedBox::square(10.0)).boxed()
        } else {
            SizedBox::square(20.0).boxed()
        }
    }
}

#[test]
pub(crate) fn a_replaced_root_render_object_is_laid_out_in_the_frame_it_is_mounted() {
    // The tester mounts the view under a root that forms no render object, so the view's
    // render object is the window's render root, which the window lays out at its own size.
    let window = Size::new(800.0, 600.0);
    let mut t = Tester::mount(Swapper { wrapped: true });
    let padding = t
        .frame()
        .only::<Mounted<RenderPadding>>()
        .expect("the wrapped form");
    assert_eq!(padding.size, Some(window), "the padding is the render root");
    let inner = t
        .frame()
        .only::<Mounted<RenderConstrainedBox>>()
        .expect("the wrapped form holds one box");
    assert_eq!(
        inner.size,
        Some(Size::new(794.0, 594.0)),
        "the box sits inside 3px of padding",
    );

    t.replace_root(Swapper { wrapped: false });

    assert!(
        t.frame().render_all::<Mounted<RenderPadding>>().is_empty(),
        "the bare form replaced the padding"
    );
    let bare = t
        .frame()
        .only::<Mounted<RenderConstrainedBox>>()
        .expect("the bare form is one box");
    assert_eq!(
        bare.size,
        Some(window),
        "the bare form's render object replaced the root, and must carry \
         committed geometry on the frame of the swap -- not be mounted \
         without ever being laid out",
    );
    t.finish();
}

/// Below the root the parent sizes itself from the child it just laid out: the fixture's box
/// under loose constraints takes the size of the form it holds, which only a replacement laid
/// out in the frame of the swap gives it.
#[test]
pub(crate) fn a_replaced_child_render_object_is_laid_out_in_the_frame_it_is_mounted() {
    let view = |wrapped| Constrain::loose(Size::new(1000.0, 1000.0)).child(Swapper { wrapped });
    let parent_size = |t: &mut Tester| {
        t.frame()
            .render_all::<Mounted<RenderConstrainedBox>>()
            .first()
            .and_then(|fixture| fixture.size)
    };
    let mut t = Tester::mount(view(true));
    assert_eq!(
        parent_size(&mut t),
        Some(Size::new(16.0, 16.0)),
        "the wrapped form is a 10px box inside 3px of padding",
    );

    t.replace_root(view(false));

    assert_eq!(
        parent_size(&mut t),
        Some(Size::new(20.0, 20.0)),
        "the parent sizes itself from the bare form, laid out in the frame of the swap",
    );
    t.finish();
}

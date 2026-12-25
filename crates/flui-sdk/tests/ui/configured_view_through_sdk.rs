//! A package that names only `flui-sdk` writes a render object as its configuration and the view
//! that hands it over.
use flui_sdk::foundation::inspect::Inspect;
use flui_sdk::rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
use flui_sdk::rendering::{BoxProtocol, RenderUpdateImpact};
use flui_sdk::view::{Child, ConfiguredView, RenderObjectContext, impl_render_view};

/// Leaves its child out of the picture while `hidden`, and keeps its place.
#[derive(RenderConfig, Inspect)]
struct RenderCurtain<T: Inspect + 'static> {
    #[affects(paint)]
    hidden: bool,
    #[affects(by = tag_change)]
    #[inspect(skip)]
    tag: Option<T>,
}

fn tag_change<T>(shown: &Option<T>, next: &Option<T>) -> RenderUpdateImpact {
    if shown.is_some() == next.is_some() {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::SEMANTICS
    }
}

impl<T: Inspect + 'static> Render for RenderCurtain<T> {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.skip_paint(|curtain| curtain.hidden);
}

#[derive(Inspect)]
struct Tag;

#[derive(Clone)]
struct Curtain {
    hidden: bool,
    child: Child,
}

impl ConfiguredView for Curtain {
    type Protocol = BoxProtocol;
    type Render = RenderCurtain<Tag>;

    fn configure(
        &self,
        _: &RenderObjectContext<'_>,
        _: Option<&Self::Render>,
    ) -> Self::Render {
        RenderCurtain {
            hidden: self.hidden,
            tag: None,
        }
    }

    flui_sdk::view::single_child_view_children!();
}

impl_render_view!(Curtain);

fn main() {
    let _view = Curtain {
        hidden: true,
        child: Child::empty(),
    };
    let mut mounted = Mounted::new(RenderCurtain {
        hidden: false,
        tag: None,
    });
    let impact = mounted.update(&mut RenderCurtain {
        hidden: true,
        tag: Some(Tag),
    });
    assert_eq!(
        impact,
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    );
    assert!(mounted.configuration().hidden);
}

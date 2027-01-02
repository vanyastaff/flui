use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(TapRegion, TapRegionScope);

/// A region around the subject, with a line that counts the taps it heard inside and outside;
/// with `scoped`, a panel beside it in a `TapRegionScope`, whose presses reach no region drawn
/// before it.
#[component]
fn Counted(
    ctx: &dyn BuildContext,
    scoped: bool,
    #[state(ctx.signal(0))] inside: Signal<u32>,
    #[state(ctx.signal(0))] outside: Signal<u32>,
) -> impl IntoView {
    let region = TapRegion::new(stage::subject())
        .on_tap_inside(move |ctx, _event| inside.update(ctx, |n| *n += 1))
        .on_tap_outside(move |ctx, _event| outside.update(ctx, |n| *n += 1));
    let panel = if scoped {
        TapRegionScope::new(stage::tile(swatch::GROUND, 96.0, 48.0)).boxed()
    } else {
        SizedBox::shrink().boxed()
    };
    Column::new((
        Row::new((region, panel)).spacing(24.0),
        Text::new(format!(
            "Inside {}, outside {}",
            inside.get(ctx),
            outside.get(ctx)
        )),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .spacing(8.0)
}

pub(super) const PAGE: Page = Page {
    slug: "tap-region",
    title: "TapRegion",
    summary: "Hears whether each tap of its window started inside or outside it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Counts the taps inside and outside it",
            build: || stage::left(Counted { scoped: false }),
        },
        Story {
            name: "A press on a TapRegionScope's panel reaches no region drawn before it",
            build: || stage::left(Counted { scoped: true }),
        },
    ],
};

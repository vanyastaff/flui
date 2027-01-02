use flui::prelude::*;
use flui::widgets::{ScrollChange, ScrollNotification};

use crate::page::{Page, Story};
use crate::pages::swatch;

shows!(ScrollListener);

/// What a listener heard last, in words.
fn heard(notification: ScrollNotification) -> String {
    let change = match notification.change {
        ScrollChange::Started => "started".to_owned(),
        ScrollChange::Moved { delta } => format!("moved by {delta:.0}"),
        ScrollChange::Ended => "ended".to_owned(),
        ScrollChange::ExtentsChanged => "extents changed".to_owned(),
        _ => "changed".to_owned(),
    };
    let metrics = notification.metrics;
    format!(
        "{change}, at {:.0} of {:.0}",
        metrics.pixels, metrics.max_scroll_extent
    )
}

/// A list under two listeners, each writing what it heard last above the list. The inner
/// one keeps the list from the outer one when `absorb` is set.
#[derive(Clone, StatefulView)]
struct TwoListeners {
    absorb: bool,
}

struct ListenerState {
    inner: Signal<String>,
    outer: Signal<String>,
}

impl StatefulView for TwoListeners {
    type State = ListenerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ListenerState {
            inner: ctx.signal("nothing yet".to_owned()),
            outer: ctx.signal("nothing yet".to_owned()),
        }
    }
}

impl ViewState<TwoListeners> for ListenerState {
    fn build(&self, view: &TwoListeners, ctx: &dyn BuildContext) -> impl IntoView {
        let (inner, outer) = (self.inner, self.outer);
        let list = ListView::builder(20, 32.0, |index| {
            Some(
                Padding::symmetric(12.0, 6.0)
                    .child(Text::new(format!("Row {}", index + 1)))
                    .boxed(),
            )
        });
        let listened = ScrollListener::new(
            ScrollListener::new(list)
                .absorb(view.absorb)
                .on_scroll(move |ctx, notification| inner.set(ctx, heard(notification))),
        )
        .on_scroll(move |ctx, notification| outer.set(ctx, heard(notification)));
        Column::new((
            Text::new(format!(
                "The listener on the list heard: {}",
                inner.get(ctx)
            )),
            Text::new(format!("The listener above it heard: {}", outer.get(ctx))),
            SizedBox::height(8.0),
            SizedBox::height(160.0).child(ColoredBox::new(swatch::GROUND).child(listened)),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "scroll-listener",
    title: "ScrollListener",
    summary: "Hears the scroll views below it start, move, end and change extents.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "absorb(false): every listener above the list hears it",
            build: || TwoListeners { absorb: false }.boxed(),
        },
        Story {
            name: "absorb(true): the listener above hears nothing",
            build: || TwoListeners { absorb: true }.boxed(),
        },
    ],
};

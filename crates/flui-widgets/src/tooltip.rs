//! [`RawTooltip`]: words that show beside a view while the user is on it.
//!
//! The Flutter counterpart is `RawTooltip` (flutter/flutter@3.50.4,
//! `packages/flutter/lib/src/widgets/raw_tooltip.dart`). Where this one differs:
//!
//! - It shows when the keyboard or assistive technology brings the focus to the view (WCAG 1.4.13).
//!   Flutter's shows for the pointer alone, so who has none never reads the name of an icon.
//! - Assistive technology shows and hides it (`ShowTooltip`, `HideTooltip`).
//! - The pointer rests on the view for half a second before the first tip, and the next one along a
//!   toolbar shows at once; Flutter's shows at once under a pointer that only crosses the view.
//! - It moves with its view as the page scrolls, and goes where the view is scrolled out.

mod layer;
mod tip;

use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::geometry::EdgeInsets;
use flui_foundation::{CreationSite, TextDirection};
use flui_interaction::focus::FocusNode;
use flui_interaction::gesture::LongPressGestureRecognizer;
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_painting::typography::TextStyle;
use flui_platform::input::capabilities::PointerKindSet;
use flui_semantics::SemanticsAction;
use flui_view::prelude::*;
use flui_view::{BoxedView, Provided, ProvidedValue};

use crate::anchored_box::AnchoredBox;
use crate::interaction::{GestureRecognizerFactory, RecognizerContext};
use crate::localization::Directionality;
use crate::observe::ObservedLeader;
use crate::overlay::Overlay;
use crate::{Container, Focus, Listener, MouseRegion, RawGestureDetector, Semantics, Text};
pub(crate) use tip::Tips;
use tip::{Said, Site, Tip};

/// Draws a tip that says the words it is given.
type TooltipLook = Rc<dyn Fn(&str, &dyn BuildContext) -> BoxedView>;

/// How long the pointer rests on a view before its tip shows.
const HOVER_DELAY: Duration = Duration::from_millis(500);
/// How long a tip stays once the finger lifted, as Flutter's `RawTooltip.touchDelay`.
const READING_TIME: Duration = Duration::from_millis(1500);
/// The most a line of the plain look takes.
const PLAIN_WIDTH: f64 = 320.0;

/// `child`, and `message` beside it while the user is on it: while the pointer rests on it, while
/// the keyboard has the focus in it, and for a while after a finger held it.
///
/// The tip goes as the pointer and the focus leave, as anything is pressed, and with Escape, which
/// leaves the focus where it is and closes nothing else. The pointer may go over to the tip. One tip
/// shows at a time, and of nested views the inner one's.
///
/// Assistive technology reads `message` with the child, as its name where it has no other. An empty
/// `message` shows nothing.
///
/// The tip needs an [`Overlay`](crate::Overlay) above it, as every [`Navigator`](crate::Navigator)
/// has; without one the child is only described.
///
/// ```no_run
/// # use flui_view::prelude::*;
/// # use flui_widgets::{RawTooltip, SizedBox};
/// # let icon = SizedBox::square(24.0);
/// let _delete = RawTooltip::new("Delete", icon);
/// ```
#[derive(Clone, StatefulView)]
pub struct RawTooltip {
    message: Rc<str>,
    child: BoxedView,
    look: TooltipLook,
    hover_delay: Duration,
    reading_time: Duration,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for RawTooltip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawTooltip")
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}

impl RawTooltip {
    /// `message` beside `child`, white on dark grey.
    #[must_use]
    #[track_caller]
    pub fn new(message: impl Into<Rc<str>>, child: impl IntoView) -> Self {
        Self {
            message: message.into(),
            child: child.into_view().boxed(),
            look: Rc::new(|message, _ctx| plain_look(message)),
            hover_delay: HOVER_DELAY,
            reading_time: READING_TIME,
            site: CreationSite::here(),
        }
    }

    /// Draws the tip with `look`, given the message and the context where the tip stands. It is laid
    /// out in the room of the overlay, so a look that says more than a word bounds its own width.
    #[must_use]
    pub fn look<V: IntoView>(
        mut self,
        look: impl Fn(&str, &dyn BuildContext) -> V + 'static,
    ) -> Self {
        self.look = Rc::new(move |message, ctx| look(message, ctx).into_view().boxed());
        self
    }

    /// How long the pointer rests on the child before the tip shows, 500 ms unless given. While the
    /// user reads along, from one tip to the next, none waits.
    #[must_use]
    pub fn hover_delay(mut self, delay: Duration) -> Self {
        self.hover_delay = delay;
        self
    }

    /// How long the tip stays once a finger that held the child lifted, 1500 ms unless given.
    #[must_use]
    pub fn reading_time(mut self, time: Duration) -> Self {
        self.reading_time = time;
        self
    }

    fn said(&self, ctx: &dyn BuildContext) -> Said {
        Said {
            message: Rc::clone(&self.message),
            look: Rc::clone(&self.look),
            // A tip needs one, and a view that shows none may stand where there is none.
            direction: Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr),
            hover_delay: self.hover_delay,
            reading_time: self.reading_time,
        }
    }
}

fn plain_look(message: &str) -> BoxedView {
    let surface = BoxDecoration::with_color(Color::rgb(0x42, 0x42, 0x42))
        .set_border_radius(Some(BorderRadius::circular(4.0)));
    Container::new()
        .constraints(flui_rendering::constraints::BoxConstraints::new(
            0.0,
            PLAIN_WIDTH,
            0.0,
            f64::INFINITY,
        ))
        .decoration(surface)
        .padding(EdgeInsets::symmetric(4.0, 8.0))
        .child(Text::new(message).style(TextStyle::default().with_color(Color::WHITE)))
        .boxed()
}

/// The tooltip nearest above a view, which keeps back while one below it has the user.
struct AroundTip(Weak<Tip>);

/// The mounted tooltip of one view.
pub struct RawTooltipState {
    tip: Rc<Tip>,
    /// Around the child: told as the focus comes into it, and never focused itself.
    node: Rc<FocusNode>,
    _focus: flui_foundation::Subscription,
}

impl fmt::Debug for RawTooltipState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawTooltipState")
            .field("is_shown", &self.tip.is_shown())
            .finish_non_exhaustive()
    }
}

impl StatefulView for RawTooltip {
    type State = RawTooltipState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let tip = Tip::new(self.said(ctx));
        let node = FocusNode::with_debug_label("RawTooltip");
        let (weak, around) = (Rc::downgrade(&tip), Rc::downgrade(&node));
        let focus = node.subscribe(move || {
            let (Some(tip), Some(node)) = (weak.upgrade(), around.upgrade()) else {
                return;
            };
            // The node around is never the primary one, which alone knows whether its focus shows.
            let is_focused = node.has_focus()
                && (tip.primary_focus()).is_some_and(|primary| primary.has_visible_focus());
            tip.because(|reasons| reasons.focused = is_focused);
        });
        RawTooltipState {
            tip,
            node,
            _focus: focus,
        }
    }
}

impl ViewState<RawTooltip> for RawTooltipState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let outgoing = self.tip.site.replace(Some(Site {
            overlay: Overlay::maybe_of(ctx),
            pipeline: ctx.pipeline_owner(),
            focus: ctx.focus_manager(),
            clock: ctx.async_driver().zip(ctx.timer()),
        }));
        drop(outgoing);
    }

    /// The tip of the tooltip around, which keeps back while this one has the user.
    fn provide(&self, _view: &RawTooltip, _ctx: &dyn BuildContext, values: &mut Provided<'_>) {
        values.value(AroundTip(Rc::downgrade(&self.tip)));
    }

    fn apply_view(&mut self, view: &RawTooltip, ctx: &dyn BuildContext) {
        self.tip
            .inside(ctx.depend_on::<AroundTip, _>(|around| Weak::clone(&around.0)));
        self.tip.say(view.said(ctx));
    }

    fn build(&self, view: &RawTooltip, _ctx: &dyn BuildContext) -> impl IntoView {
        let tell = |change: fn(&Tip)| {
            let tip = Rc::downgrade(&self.tip);
            move || {
                if let Some(tip) = tip.upgrade() {
                    change(&tip);
                }
            }
        };
        let comes = tell(|tip| tip.because(|reasons| reasons.hovered = true));
        let goes = tell(|tip| tip.because(|reasons| reasons.hovered = false));
        let pressed = tell(Tip::dismiss);
        // Asked for by assistive technology, it goes by itself, as after a finger: nothing says when
        // the reader is done with it.
        let shows = tell(|tip| {
            tip.because(|reasons| reasons.held = true);
            tip.because(|reasons| reasons.held = false);
        });
        let hides = tell(Tip::dismiss);

        // With nothing to show, the views stay and do nothing: the child keeps its state.
        let says = !view.message.is_empty();
        let mut described = Semantics::new();
        if says {
            described = described.tooltip(&*view.message);
        }
        let shows_it = says && self.tip.has_overlay();
        if shows_it {
            described = described
                .on_action(SemanticsAction::ShowTooltip, move |_ctx, _call| shows())
                .on_action(SemanticsAction::HideTooltip, move |_ctx, _call| hides());
        }
        let described = described.child(view.child.clone());
        let focus = Focus::new(described)
            .focus_node(Rc::clone(&self.node))
            .can_request_focus(false)
            .skip_traversal(true)
            .include_semantics(false);
        let mut held = RawGestureDetector::new()
            .behavior(HitTestBehavior::DeferToChild)
            .gestures_offered_by("ShowTooltip, and the focus of the keyboard")
            .child(focus);
        if shows_it {
            held = held.recognizer(Hold(Rc::downgrade(&self.tip)));
        }
        let told = Listener::new()
            .on_pointer_down(move |_ctx, _dispatch| pressed())
            .child(held);
        let hovered = MouseRegion::new()
            .on_enter(move |_ctx, _pointer, _at| comes())
            .on_exit(move |_ctx, _pointer, _at| goes())
            .child(told);
        ObservedLeader::new(
            self.tip.link,
            Child::some(AnchoredBox::new(self.tip.target.clone(), hovered).into_view()),
        )
    }

    fn dispose(&mut self) {
        self.tip.retire();
    }
}

impl ProvidedValue for AroundTip {
    fn update_should_notify(&self, old: &Self) -> bool {
        !Weak::ptr_eq(&self.0, &old.0)
    }
}

/// A finger that rests on the view shows its tip.
struct Hold(Weak<Tip>);

impl GestureRecognizerFactory for Hold {
    type Recognizer = LongPressGestureRecognizer;

    fn create(&self, ctx: &RecognizerContext) -> Rc<Self::Recognizer> {
        let hold = |is_held: bool| {
            let tip = Weak::clone(&self.0);
            move || {
                if let Some(tip) = tip.upgrade() {
                    tip.because(|reasons| reasons.held = is_held);
                }
            }
        };
        let (rests, lifts, stops) = (hold(true), hold(false), hold(false));
        LongPressGestureRecognizer::builder(ctx.arena().clone())
            .settings(ctx.settings().clone())
            .allowed_devices(PointerKindSet::TOUCH)
            .on_long_press(rests)
            .on_long_press_end(move |_details| lifts())
            .on_long_press_cancel(move |_details| stops())
            .build()
    }

    fn update(&self, _recognizer: &Self::Recognizer) {}
}

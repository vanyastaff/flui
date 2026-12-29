//! A list that is changed off the owner thread, one change at a time
//! ([`crate::lane`]), so the last list set is the one that stays.

use flui_platform::capability::{ProviderContext, Resolver};
use flui_platform::{Unsupported, UnsupportedReason};

use super::{QuickAction, QuickActionBackend, QuickActionCapability, QuickActionChange};
use crate::lane::{self, Lane, Service};
use crate::off_owner::OffOwner;

/// The system's list, changed by a call that blocks.
pub(crate) trait ActionList {
    /// Show `actions` in place of what is shown; none takes the list down.
    fn set(&self, actions: &[QuickAction]) -> QuickActionChange;
}

/// One change, with where its answer goes.
pub(crate) struct Change {
    actions: Vec<QuickAction>,
    answer: Resolver<QuickActionChange>,
}

impl lane::Request for Change {
    fn refuse(self) {
        let refusal = Unsupported::of::<QuickActionCapability>(UnsupportedReason::Unavailable);
        // The owner retiring first leaves nothing waiting for the answer.
        let _ = self.answer.resolve(Err(refusal.into()));
    }
}

/// [`QuickActionBackend`] over an [`ActionList`], changed through the runtime's lane.
pub(crate) struct LaneQuickActions {
    lane: Lane<Change>,
    start: Box<dyn Fn(Service<Change>)>,
}

impl LaneQuickActions {
    /// The lane of the runtime acquiring in `ctx`. Each turn of it is served on a
    /// thread that holds one of `places`, where `reach` makes the list.
    pub(crate) fn new<L: ActionList>(
        ctx: &ProviderContext<'_>,
        places: OffOwner,
        reach: impl Fn() -> L + Send + Sync + 'static,
    ) -> Self {
        Self {
            lane: Lane::clone(&ctx.runtime_local::<Lane<Change>>()),
            start: Box::new(lane::blocking(
                places,
                "flui-quick-actions",
                move |service| {
                    serve(service, &reach());
                    std::future::ready(())
                },
            )),
        }
    }
}

/// Make each change of the line on `list`, until none is left.
fn serve(mut service: Service<Change>, list: &impl ActionList) {
    while let Some(Change { actions, answer }) = service.next() {
        let _ = answer.resolve(list.set(&actions));
    }
}

impl QuickActionBackend for LaneQuickActions {
    fn set(&self, actions: Vec<QuickAction>, answer: Resolver<QuickActionChange>) {
        self.lane.ask(&*self.start, Change { actions, answer });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use flui_foundation::sync::CrossThreadMutex;

    use super::{ActionList, LaneQuickActions};
    use crate::off_owner::OffOwner;
    use crate::quick_actions::{QuickAction, QuickActionBackend as _, QuickActionChange};
    use crate::testing::owner::TestOwner;

    /// A list that says it was asked, and takes the change once a word came on `go`.
    #[derive(Clone)]
    struct Slow {
        asked: mpsc::Sender<()>,
        go: Arc<CrossThreadMutex<mpsc::Receiver<()>>>,
        shown: Arc<CrossThreadMutex<Vec<String>>>,
    }

    impl ActionList for Slow {
        fn set(&self, actions: &[QuickAction]) -> QuickActionChange {
            let _ = self.asked.send(());
            let _ = self.go.lock().recv();
            let titles = actions.iter().map(|action| action.title.as_str());
            self.shown.lock().push(titles.collect());
            Ok(())
        }
    }

    /// Two handles of a runtime share one line, so the list set last is the last the
    /// system hears of, though the first change takes long.
    ///
    /// Red-check: give each handle a lane of its own.
    /// ```diff
    /// src/quick_actions/lane.rs
    /// -            lane: Lane::clone(&ctx.runtime_local::<Lane<Change>>()),
    /// +            lane: Lane::default(),
    /// ```
    #[test]
    fn the_list_set_last_is_the_one_that_stays() {
        let owner = TestOwner::new();
        let ctx = owner.ctx(None);
        let (go, wait) = mpsc::channel();
        let (asked, was_asked) = mpsc::channel();
        let list = Slow {
            asked,
            go: Arc::new(CrossThreadMutex::new(wait)),
            shown: Arc::default(),
        };
        let handle = || {
            let list = list.clone();
            LaneQuickActions::new(&ctx, OffOwner::default(), move || list.clone())
        };
        let handles = [handle(), handle()];
        let changes: Vec<_> = handles
            .iter()
            .zip(["first", "last"])
            .map(|(handle, title)| {
                let (change, answer) = owner.completions().pending();
                handle.set(vec![QuickAction::new(title, "notes:///")], answer);
                change
            })
            .collect();
        was_asked.recv().expect("the first change is made");
        assert!(!handles[0].lane.is_empty(), "the last one waits for it");
        go.send(()).expect("the list waits");
        go.send(()).expect("the list waits");
        for change in changes {
            assert_eq!(owner.settle(change), Ok(Ok(())));
        }
        assert_eq!(*list.shown.lock(), ["first", "last"]);
    }
}

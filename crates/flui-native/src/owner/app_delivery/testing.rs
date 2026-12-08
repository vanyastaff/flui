//! A delivery bound to an application handler from the crate's test kit
//! ([`crate::testing::app`]), for the loops' and features' own tests.

use std::rc::Rc;
use std::sync::Arc;

pub(crate) use crate::testing::app::{AppCall, AppLog, on_ready};

use super::AppDelivery;
use crate::owner::signal::{OwnerSignal, OwnerTurnSlot};
use crate::owner::{DirectOwnerHooks, OwnerHooks, OwnerPlatform};
use crate::platform::{AppHandler, Platform};

/// A delivery bound to a handler on this thread over a headless platform, and
/// the platform and owner hooks the delivery holds weakly.
pub(crate) struct Bound {
    pub(crate) delivery: Rc<AppDelivery>,
    pub(crate) platform: Rc<dyn Platform>,
    pub(crate) hooks: Rc<dyn OwnerHooks>,
    _turn: Rc<OwnerTurnSlot>,
}

impl Bound {
    /// The owner capability `ready` is handed.
    pub(crate) fn owner(&self) -> OwnerPlatform {
        OwnerPlatform::new(Rc::clone(&self.platform), Rc::clone(&self.hooks))
    }
}

/// `delivery` bound to `handler` on this thread, over a headless platform.
pub(crate) fn bind(delivery: Rc<AppDelivery>, handler: Rc<dyn AppHandler>) -> Bound {
    let platform: Rc<dyn Platform> = Rc::new(crate::testing::HeadlessPlatform::new());
    let signal = OwnerSignal::new(Arc::new(|| Ok(())));
    let turn = Rc::default();
    let hooks: Rc<dyn OwnerHooks> = Rc::new(DirectOwnerHooks::with_signal(
        Rc::clone(&platform),
        signal,
        &turn,
        Arc::new(|| {}),
    ));
    delivery.bind(handler, &platform, &hooks);
    Bound {
        delivery,
        platform,
        hooks,
        _turn: turn,
    }
}

/// A new delivery bound to `handler`, whose `ready` has run.
pub(crate) fn bound(handler: Rc<dyn AppHandler>) -> Bound {
    let run = bind(Rc::new(AppDelivery::new()), handler);
    run.delivery
        .ready(run.owner())
        .expect("the recording handler's bootstrap succeeds");
    run
}

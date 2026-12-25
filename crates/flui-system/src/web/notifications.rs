//! Notifications of a page: the browser's `Notification`.
//!
//! Without a service worker, which an application of one page does not have, a
//! browser shows a notification without buttons and hands a press back only
//! while the page is open: the page then comes forward and opens the link. A
//! browser of a phone shows none that way and says so when one is posted.
//! Browsers let a page ask its user only from a click or a key press.

use std::cell::RefCell;
use std::rc::Rc;

use flui_platform::capability::{AppLinkRefused, AppLinks, ProviderContext, Resolver};
use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{NotificationOptions, NotificationPermission as Said};

use super::page::{Page, property};
use crate::notifications::{
    Notification, NotificationBackend, NotificationCapability, NotificationChange,
    NotificationError, NotificationId, NotificationPermission, PermissionAnswer,
};

/// The notifications of the runtime the browser shows now: only what posted
/// one can take it down.
#[expect(
    clippy::disallowed_types,
    reason = "an application makes the ids of what it is sent"
)]
type Shown = RefCell<std::collections::HashMap<NotificationId, web_sys::Notification>>;

/// A page's notifications.
pub(crate) struct WebNotifications {
    page: Rc<Page>,
    links: AppLinks,
    shown: Rc<Shown>,
}

impl WebNotifications {
    /// The notifications of `page`'s browser.
    ///
    /// # Errors
    ///
    /// `NotOnThisDevice` for a browser without them: Safari on an iPhone, or
    /// any in an insecure context.
    pub(crate) fn try_new(page: Rc<Page>, ctx: &ProviderContext<'_>) -> Result<Self, Unsupported> {
        property(page.view().as_ref(), "Notification").ok_or(Unsupported::of::<
            NotificationCapability,
        >(
            UnsupportedReason::NotOnThisDevice,
        ))?;
        Ok(Self {
            page,
            links: ctx
                .app_links()
                .map_err(Unsupported::of::<NotificationCapability>)?,
            shown: ctx.runtime_local(),
        })
    }

    /// Have the browser show `notification` under `id`.
    fn show(&self, id: NotificationId, notification: Notification) -> NotificationChange {
        if permission(web_sys::Notification::permission()) != NotificationPermission::Granted {
            return Err(NotificationError::Denied);
        }
        let options = NotificationOptions::new();
        // The browser replaces the one of the same tag.
        options.set_tag(id.as_str());
        if let Some(body) = &notification.body {
            options.set_body(body);
        }
        // The browser of a phone throws: only a service worker shows one there.
        let shown = web_sys::Notification::new_with_options(&notification.title, &options)
            .map_err(|_| {
                Unsupported::of::<NotificationCapability>(UnsupportedReason::NotOnThisDevice)
            })?;
        // The functions live as long as the browser keeps the notification,
        // which may be longer than the runtime.
        shown.set_onclick(Some(self.when_pressed(notification.link).unchecked_ref()));
        shown.set_onclose(Some(self.when_closed(id.clone()).unchecked_ref()));
        self.shown.borrow_mut().insert(id, shown);
        Ok(())
    }

    /// Opens `link` in the page and brings it forward.
    fn when_pressed(&self, link: String) -> JsValue {
        let (links, view) = (self.links.clone(), self.page.view().clone());
        Closure::<dyn FnMut(web_sys::Event)>::new(move |pressed: web_sys::Event| {
            let opened = links.open(link.clone());
            let _ = view.focus();
            if let Err(refused) = opened {
                tracing::warn!(%refused, "a pressed notification opened nothing");
                if refused == AppLinkRefused::Full {
                    // It stays for another press.
                    return;
                }
            }
            if let Some(pressed) = target(&pressed) {
                pressed.close();
            }
        })
        .into_js_value()
    }

    /// Forgets the notification under `id`, unless another took its place.
    fn when_closed(&self, id: NotificationId) -> JsValue {
        let shown = Rc::downgrade(&self.shown);
        Closure::<dyn FnMut(web_sys::Event)>::new(move |closed: web_sys::Event| {
            let Some(shown) = shown.upgrade() else {
                return;
            };
            let mut shown = shown.borrow_mut();
            if shown.get(&id) == target(&closed).as_ref() {
                shown.remove(&id);
            }
        })
        .into_js_value()
    }
}

fn target(event: &web_sys::Event) -> Option<web_sys::Notification> {
    event.target()?.dyn_into().ok()
}

fn permission(said: Said) -> NotificationPermission {
    match said {
        Said::Granted => NotificationPermission::Granted,
        Said::Denied => NotificationPermission::Denied,
        _ => NotificationPermission::NotAsked,
    }
}

impl NotificationBackend for WebNotifications {
    fn post(
        &self,
        id: NotificationId,
        notification: Notification,
        answer: Resolver<NotificationChange>,
    ) {
        // A retired owner has nobody left to answer, here and below.
        let _ = answer.resolve(self.show(id, notification));
    }

    fn withdraw(&self, id: NotificationId, answer: Resolver<NotificationChange>) {
        // Released before the call, which may run the closing at once.
        let shown = self.shown.borrow_mut().remove(&id);
        if let Some(shown) = shown {
            shown.close();
        }
        let _ = answer.resolve(Ok(()));
    }

    fn permission(&self, answer: Resolver<PermissionAnswer>) {
        let _ = answer.resolve(Ok(permission(web_sys::Notification::permission())));
    }

    fn ask(&self, answer: Resolver<PermissionAnswer>) {
        let Ok(asking) = web_sys::Notification::request_permission() else {
            let _ = answer.resolve(Err(SystemFailure::MalformedAnswer.into()));
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            // Whatever became of the question, the browser states what holds.
            let _ = JsFuture::from(asking).await;
            let _ = answer.resolve(Ok(permission(web_sys::Notification::permission())));
        });
    }
}

//! Popups over a page of a router: the themes they inherit and the handle that dismisses each.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_widgets::prelude::*;
use flui_widgets::{
    InheritedTheme, InheritedThemeCapture, Nested, Outlet, PageError, PageHandle, PopupRoute, Text,
};

use crate::common::settled_in_window;

/// Local `InheritedThemeCapture` on a shell page survives the inner `Outlet`
/// navigator boundary and reaches popups opened from inside `Outlet`, and
/// `PageHandle::{push_popup_with_handle, dismiss, dismiss_with}` target a
/// specific popup (top, covered, wrong result type, already dismissed).
#[test]
pub(crate) fn local_shell_theme_reaches_outlet_popups_and_targeted_popup_dismiss() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    struct AccentToken(u8);

    #[derive(Clone)]
    struct AccentTheme {
        token: AccentToken,
        child: BoxedView,
    }

    flui_view::impl_inherited_view!(AccentTheme);

    impl flui_view::InheritedView for AccentTheme {
        type Data = AccentToken;

        fn data(&self) -> &Self::Data {
            &self.token
        }

        fn update_should_notify(&self, old: &Self) -> bool {
            self.token != old.token
        }

        fn child(&self) -> &BoxedView {
            &self.child
        }
    }

    impl InheritedTheme for AccentTheme {
        fn wrap(&self, _ctx: &dyn BuildContext, child: BoxedView) -> BoxedView {
            Self {
                token: self.token,
                child,
            }
            .boxed()
        }
    }

    impl AccentTheme {
        fn provide(token: AccentToken, child: impl IntoView) -> BoxedView {
            let inner = Self {
                token,
                child: child.into_view().boxed(),
            };
            InheritedThemeCapture::new::<Self, AccentToken>(
                Rc::new(token),
                |tok, _ctx, child| {
                    Self {
                        token: **tok,
                        child,
                    }
                    .boxed()
                },
                inner,
            )
            .boxed()
        }

        fn of(ctx: &dyn BuildContext) -> AccentToken {
            ctx.depend_on::<Self, _>(|t| t.token).unwrap_or_default()
        }
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum OutletSub {
        #[route("/")]
        Index,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellApp {
        #[nest("/shell")]
        Shell(Nested<OutletSub>),
    }

    let inner_page: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let ip = Rc::clone(&inner_page);
    let outlet_router = Router::new(
        ShellApp::Shell(Nested::new(OutletSub::Index)),
        move |_route: &ShellApp, _ctx| {
            let ip = Rc::clone(&ip);
            AccentTheme::provide(
                AccentToken(42),
                Outlet::<OutletSub>::new(move |_: &OutletSub, ctx| {
                    *ip.borrow_mut() = PageHandle::of(ctx);
                    Text::new("Inside Outlet").boxed()
                }),
            )
        },
    );
    let root_themed = AccentTheme::provide(AccentToken(1), outlet_router);
    let mut t = settled_in_window(root_themed, 400, 400);

    let page_in_outlet = inner_page.borrow().clone().expect("inner page handle");
    let seen_token = Rc::new(Cell::new(AccentToken(0)));
    let st = Rc::clone(&seen_token);
    let (popup1_handle, popup1_result) = page_in_outlet
        .push_popup_with_handle(PopupRoute::<u32>::new(move |ctx, _, _| {
            st.set(AccentTheme::of(ctx));
            Text::new("Popup 1").boxed()
        }))
        .expect("push popup 1");
    t.wait_settled();
    assert_eq!(
        seen_token.get(),
        AccentToken(42),
        "popup opened from inside Outlet must inherit shell page's local theme"
    );

    let (popup2_handle, popup2_result) = page_in_outlet
        .push_popup_with_handle(PopupRoute::<()>::new(|_, _, _| {
            Text::new("Popup 2").boxed()
        }))
        .expect("push popup 2");
    t.wait_settled();

    assert!(matches!(
        popup1_handle.dismiss_with("wrong_type"),
        Err(PageError::ResultType { .. })
    ));
    assert_eq!(popup1_handle.dismiss_with(77_u32), Ok(true));
    t.wait_settled();
    assert_eq!(popup1_result.try_take(), Some(Some(77_u32)));
    assert_eq!(popup2_result.try_take(), None);
    assert_eq!(popup1_handle.dismiss(), Err(PageError::Gone));

    assert_eq!(popup2_handle.dismiss(), Ok(true));
    t.wait_settled();
    assert_eq!(popup2_result.try_take(), Some(None));
    assert_eq!(popup2_handle.dismiss(), Err(PageError::Gone));
    t.finish();
}

//! Edge's ways into the engine: each handler handed to Edge is made here, so that a panic behind
//! it never unwinds into COM.
//!
//! A handler that decides something for the page refuses first and allows after: a panic between
//! the two leaves the refusal standing.

/// A handler of the type `$handler`, which Edge calls with `$from` and `$told`.
macro_rules! handler {
    ($handler:ident, |$from:tt, $told:tt| $body:expr) => {
        $handler::create(Box::new(move |$from, $told| {
            flui_foundation::panic::os_entry(
                stringify!($handler),
                (),
                flui_foundation::panic::AfterPanic::Answer(|()| {
                    Err(windows::Win32::Foundation::E_FAIL.into())
                }),
                || $body,
            )
        }))
    };
}

pub(super) use handler;

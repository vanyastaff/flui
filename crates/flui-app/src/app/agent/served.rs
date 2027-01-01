//! The server's transport, built where it has one: a debug build, or one with the `driver`
//! feature, on a system with local sockets, or in a page. The conversation itself is
//! [`flui_runtime::agent`]'s.

mod account;
#[cfg(any(unix, windows))]
mod connection;
#[cfg(any(unix, windows))]
mod endpoint;
mod hook;
mod launch;
// The page's transport; its conversation is built on every host's tests.
#[cfg(any(target_arch = "wasm32", test))]
mod page;

/// The transport this target serves on: a local socket, or a page export.
#[cfg(any(unix, windows))]
use self::endpoint as transport;
#[cfg(target_arch = "wasm32")]
use self::page::web as transport;
#[cfg(any(unix, windows))]
use flui_foundation::panic::catch;
use flui_protocol::app::HeapReading;

pub(crate) use self::account::AppAccount;
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub(crate) use self::account::LaterAccount;
pub(crate) use self::hook::DriverAgent;
pub(crate) use self::launch::Launch;
#[cfg(all(test, any(unix, windows)))]
pub(crate) use flui_runtime::agent::Limits;

/// Emits what `event` traces, contained: a subscriber is user code, and one
/// that panics must not take down the agent thread it runs on, nor the work
/// that thread accepted. Used for every trace on the agent's own threads.
#[cfg(any(unix, windows))]
pub(super) fn trace(event: impl FnOnce()) {
    drop(catch(event));
}

/// What the application holds on its heap, which `app.memory` answers.
fn read_heap() -> HeapReading {
    flui_foundation::heap::held().map_or_else(
        || HeapReading::NotMeasured {
            reason: "this build does not count it: the `heap-count` feature of `flui` does"
                .to_owned(),
        },
        |bytes| HeapReading::InUse { bytes },
    )
}

/// Install an agent for `launch` on `config`, after the application's own
/// hooks. The agent answers for the application as `config` says it was before that: the hooks
/// `app.config` names are the application's own. The hello lists the `native` recording layer
/// when `records_native`. Returns what the agent answers of the application, for the loop to
/// replace when it composes another.
pub(crate) fn install(
    config: &mut crate::AppConfig,
    launch: Launch,
    disconnect: &std::sync::Arc<super::Disconnect>,
    records_native: bool,
) -> AppAccount {
    let account = AppAccount::new(account::ServedApplication::of(config));
    let agent = DriverAgent::new(
        launch,
        account.clone(),
        std::sync::Arc::clone(disconnect),
        records_native,
    );
    config.dev_agent = Some(crate::app::dev_agent::DevAgent::with(
        config.dev_agent.take(),
        agent,
    ));
    account
}

#[cfg(all(test, any(unix, windows)))]
mod tests;

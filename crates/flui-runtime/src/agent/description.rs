//! What the service says of the application: the build the hello and `app.build` name, and the
//! configuration `app.config` answers (ADR-0403 §6).

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::app::AppConfigReading;
use flui_protocol::session::AppDescription;

/// What stands now of the application, replaced whole when another takes over.
///
/// Every value passes [`bounded`] on its way in, so each host's answers have the same bounds and
/// name the FLUI they were built with, whatever the host filled in.
pub(super) struct ApplicationDescription {
    /// Locked only to clone or to swap a value: what a swap displaces is dropped after it.
    current: CrossThreadMutex<Description>,
}

#[derive(Debug, Clone)]
struct Description {
    app: AppDescription,
    config: Option<AppConfigReading>,
}

impl ApplicationDescription {
    pub(super) fn new(app: AppDescription, config: Option<AppConfigReading>) -> Self {
        Self {
            current: CrossThreadMutex::new(bounded(app, config)),
        }
    }

    pub(super) fn replace(&self, app: AppDescription, config: Option<AppConfigReading>) {
        let next = bounded(app, config);
        let displaced = std::mem::replace(&mut *self.current.lock(), next);
        drop(displaced);
    }

    pub(super) fn app(&self) -> AppDescription {
        self.current.lock().app.clone()
    }

    pub(super) fn config(&self) -> Option<AppConfigReading> {
        self.current.lock().config.clone()
    }

    pub(super) fn has_config(&self) -> bool {
        self.current.lock().config.is_some()
    }
}

fn bounded(app: AppDescription, config: Option<AppConfigReading>) -> Description {
    Description {
        app: app.with_flui(env!("CARGO_PKG_VERSION")).bounded(),
        config: config.map(AppConfigReading::bounded),
    }
}

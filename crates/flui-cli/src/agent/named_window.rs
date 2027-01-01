//! A window as a person names it with `--window`: a handle a front end showed, with the run of the
//! app it is of (ADR-0502).

use std::str::FromStr;

use flui_driver::rows::qualify_refusal;
use flui_driver::{Driver, Error};
use flui_protocol::session::QualifiedHandle;
use flui_protocol::tree::WindowId;

use crate::error::{CliError, CliResult};

/// Where a person reads the handle of a window.
const NAMES_THEM: &str = "`flui drive window list` names the windows there are (`w3@7f2m`)";

/// A window with the run of the app it is of.
#[derive(Debug)]
pub(crate) struct NamedWindow(QualifiedHandle<WindowId>);

impl FromStr for NamedWindow {
    type Err = CliError;

    fn from_str(written: &str) -> Result<Self, Self::Err> {
        let refused = |why: String| Err(CliError::Usage(format!("{why}; {NAMES_THEM}")));
        let Ok(window) = QualifiedHandle::unmarked(written).parse::<WindowId>() else {
            return refused(format!("`{written}` is not a window handle"));
        };
        match QualifiedHandle::read(written) {
            Ok(QualifiedHandle { run, .. }) => Ok(Self(QualifiedHandle::new(window, run))),
            Err(why) => refused(format!("`{written}`: {why}")),
        }
    }
}

impl NamedWindow {
    /// The window's handle in the run `app` is a connection to.
    ///
    /// # Errors
    ///
    /// [`CliError::Refused`] when it is of another run.
    pub(crate) fn in_app(&self, app: &Driver) -> CliResult<WindowId> {
        if self.0.run == app.hello().epoch.mark() {
            return Ok(self.0.handle);
        }
        Err(CliError::Refused(format!(
            "`{}` is of another run of the app than the one that answers now; {NAMES_THEM}",
            self.0
        )))
    }
}

/// `window` of the run `app` is a connection to, as a person reads it and gives it back.
pub(crate) fn shown(window: WindowId, app: &Driver) -> QualifiedHandle<WindowId> {
    QualifiedHandle::new(window, app.hello().epoch.mark())
}

/// `error`, what a call to `app` ended with, with the run of that app behind each handle it names.
pub(crate) fn of_its_run(error: Error, app: &Driver) -> Error {
    if error.code().is_none() {
        return error;
    }
    let mut refusal = error.to_wire();
    qualify_refusal(&mut refusal, app.hello().epoch.mark());
    Error::from_wire(refusal)
}

//! The Chrome lane's internals its tests reach (ADR-0243): the page's server, and a page in a real Chrome with
//! the lane on it and no FLUI app. None of it is the driver's API: a launch reaches them through
//! `Artifact::WasmBundle`.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

pub use crate::lane::chrome::page::{
    CONNECTION_DEADLINE, MAX_HEAD, PageServer, READ_TIMEOUT, resolve as page_file,
};

use crate::error::Result;
use crate::lane::chrome::ChromeLane;
use crate::lane::chrome::devtools::{PageLines, Session, returned};

/// A page in the Chrome of this host, started and loaded as a launch does.
pub struct ChromePage {
    session: Session,
    _lines: PageLines,
}

impl ChromePage {
    /// Serve `directory` and open its `index.html` in a tab of `viewport`.
    ///
    /// # Errors
    ///
    /// As a launch of a web build, up to the page's load.
    pub fn open(directory: &Path, viewport: (u32, u32)) -> Result<Self> {
        let token = crate::launch::launch_token()?;
        let (session, lines) = crate::lane::chrome::launch(directory, viewport, &token)?;
        Ok(Self {
            session,
            _lines: lines,
        })
    }

    /// The lane on its tab.
    #[must_use]
    pub fn lane(&self) -> ChromeLane {
        ChromeLane::new(self.session.clone())
    }

    /// What `function`, called in the page, returns, a promise awaited.
    ///
    /// # Errors
    ///
    /// What it throws, or the browser's failure.
    pub fn call(&self, function: &str) -> Result<Value> {
        let answer = self
            .session
            .evaluate(function, &[], Duration::from_secs(10));
        Ok(returned(answer, "Runtime.evaluate")?
            .get_mut("value")
            .map_or(Value::Null, Value::take))
    }

    /// Sends the tab to `url`, and does not wait for it to load.
    ///
    /// # Errors
    ///
    /// The browser's.
    pub fn navigate(&self, url: &str) -> Result<()> {
        let to = serde_json::json!({ "url": url });
        self.session
            .asked("Page.navigate", to, Duration::from_secs(10))
            .map(drop)
    }

    /// Crashes the page, as `chrome://crash` does.
    pub fn crash(&self) {
        // It leaves its command without an answer.
        let _ = self
            .session
            .command("Page.crash", Value::Null, Duration::from_millis(100));
    }
}

impl std::fmt::Debug for ChromePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChromePage").finish_non_exhaustive()
    }
}

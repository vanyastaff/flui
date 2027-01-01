//! How a web app's page is handed its launch: the script a launcher installs before the app's
//! module runs, the Chrome lane's and `flui run --agent`'s alike (ADR-0288 §7).

use flui_protocol::launch::PAGE_LAUNCH_GLOBAL;
use serde_json::{Map, Value};

/// The origin a session's app is served at, as `location.origin` writes it
/// (`http://127.0.0.1:8080`).
///
/// A tab goes where its page sends it. Only a document of this origin is the app: another site's
/// could keep the token it is given, or answer a client in the app's place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageOrigin(String);

impl PageOrigin {
    /// The origin of `url`; `None` when it is no `http` or `https` URL of a host.
    #[must_use]
    pub fn of(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        let default_port = match &*scheme {
            "http" => ":80",
            "https" => ":443",
            _ => return None,
        };
        let authority = rest.split(['/', '\\', '?', '#']).next()?;
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let authority = authority.to_ascii_lowercase();
        let authority = authority.strip_suffix(default_port).unwrap_or(&authority);
        Some(Self(format!("{scheme}://{authority}")))
    }

    /// The origin as a browser writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the document is another origin's, as a JavaScript expression that is evaluated in
    /// it: no page can put another value in its `location`.
    #[must_use]
    pub fn foreign_origin_script(&self) -> String {
        format!("location.origin !== {}", Value::from(&*self.0))
    }
}

/// The preload that installs the launch object of the app served at `origin`: `values` are the
/// launch's keys (`flui_protocol::launch::ENDPOINT_EXTRA`, …) and their values. Only a top-level
/// document of that origin is given it: a frame inside the page is no app the session started, and
/// neither is another site the tab was sent to.
#[must_use]
pub fn preload(origin: &PageOrigin, values: &[(&str, &str)]) -> String {
    let object = values
        .iter()
        .map(|&(key, value)| (key.to_owned(), Value::from(value)))
        .collect::<Map<String, Value>>();
    format!(
        "() => {{ if ({foreign} || globalThis.parent !== globalThis) {{ return; }} \
         globalThis[{global}] = {object}; }}",
        foreign = origin.foreign_origin_script(),
        global = Value::from(PAGE_LAUNCH_GLOBAL),
        object = Value::Object(object),
    )
}

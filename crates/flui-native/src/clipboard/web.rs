//! The web host's clipboard: the Navigator Clipboard API.
//!
//! A read asks `navigator.clipboard.readText()` and answers when its promise
//! settles. The browser may refuse it (no user gesture, a denied permission,
//! an insecure context, no Clipboard API at all); the read then answers with
//! the text of this page's last write the clipboard took
//! (`clipboard::page`), so copy and paste inside the application keep
//! working where the system clipboard is out of reach. Before the page wrote
//! anything, a refusal answers its reason: [`ClipboardError::Denied`] for a
//! permission, [`ClipboardError::Unavailable`] otherwise. A write goes to
//! `navigator.clipboard.writeText()` and answers when the browser's promise
//! settles; the page keeps its text only if the clipboard took it, and a
//! page with no Clipboard API keeps every write for itself, answering
//! [`ClipboardError::ApplicationOnly`].

#![forbid(unsafe_code)]

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardRead,
    ClipboardWrite, ClipboardWritten, Concealment, ExpiryClearing, capability::Resolver,
    transfer::data::TransferPayload,
};
use wasm_bindgen_futures::JsFuture;

use crate::clipboard::page::PageClipboard;
use crate::host::{
    ExpiredClear, ExpiredEntry, NativeClipboard, admit_payload_bytes, admit_text, host_text,
};

pub struct WebClipboard {
    /// What this page holds: the answer to a read the browser refuses, and
    /// the clipboard where the Navigator Clipboard API is missing.
    page: Rc<PageClipboard>,
    /// Whether a concealed write has warned that it was an ordinary one.
    degraded: Cell<bool>,
}

// Owner-local (ADR-0327 §1): the page has one thread, and the loop that holds
// the clipboard and the tasks that wait for its promises stay on it.
static_assertions::assert_not_impl_any!(WebClipboard: Send, Sync);

impl std::fmt::Debug for WebClipboard {
    // Hand-written: the cached text may be private to the user.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebClipboard").finish_non_exhaustive()
    }
}

impl WebClipboard {
    pub fn new() -> Self {
        Self {
            page: Rc::default(),
            degraded: Cell::new(false),
        }
    }
}

/// The page's Navigator Clipboard API, or `None` where it lacks `method`:
/// an insecure context or an older browser leaves `navigator.clipboard`
/// undefined, and calling into it would throw before any promise exists.
fn system_clipboard(method: &str) -> Option<web_sys::Clipboard> {
    let navigator = web_sys::window()?.navigator();
    let clipboard =
        js_sys::Reflect::get(&navigator, &wasm_bindgen::JsValue::from_str("clipboard")).ok()?;
    if clipboard.is_undefined() || clipboard.is_null() {
        return None;
    }
    // Firefox long had the object without `readText`.
    let callable =
        js_sys::Reflect::get(&clipboard, &wasm_bindgen::JsValue::from_str(method)).ok()?;
    if !callable.is_function() {
        return None;
    }
    Some(wasm_bindgen::JsCast::unchecked_into(clipboard))
}

impl NativeClipboard for WebClipboard {
    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        let page = Rc::clone(&self.page);
        let Some(clipboard) = system_clipboard("readText") else {
            let text = page.refused_read(ClipboardError::Unavailable);
            // A retired owner has nobody left to answer.
            let _ = answer.resolve(text);
            return;
        };
        let promise = clipboard.read_text();
        wasm_bindgen_futures::spawn_local(async move {
            let text = match JsFuture::from(promise).await {
                Ok(value) => wasm_bindgen::JsCast::dyn_ref::<js_sys::JsString>(&value).map_or(
                    Ok(None),
                    // Measured in UTF-16 units before the copy into Rust.
                    |text| {
                        let units = usize::try_from(text.length()).unwrap_or(usize::MAX);
                        admit_text(units)?;
                        host_text(String::from(text))
                    },
                ),
                Err(refusal) => {
                    tracing::debug!(
                        ?refusal,
                        "the browser refused a clipboard read; answering this page's last write"
                    );
                    page.refused_read(refusal_error(&refusal))
                }
            };
            let _ = answer.resolve(text);
        });
    }

    fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        let page = Rc::clone(&self.page);
        if let Some(clipboard) = system_clipboard("read") {
            let promise = clipboard.read();
            wasm_bindgen_futures::spawn_local(async move {
                let outcome = match JsFuture::from(promise).await {
                    Ok(items_val) => read_web_clipboard_items(&items_val, &ask).await,
                    Err(refusal) => {
                        tracing::debug!(
                            ?refusal,
                            "the browser refused a rich clipboard read; answering this page's last write"
                        );
                        page.refused_read_payload(&ask, refusal_error(&refusal))
                    }
                };
                let _ = answer.resolve(outcome);
            });
            return;
        }
        // Fallback when `navigator.clipboard.read` is absent (older Firefox):
        // try `readText` if plain text is accepted, otherwise page cache.
        if ask.formats().contains(&ClipboardFormat::Text)
            && let Some(clipboard) = system_clipboard("readText")
        {
            let promise = clipboard.read_text();
            wasm_bindgen_futures::spawn_local(async move {
                let outcome =
                    match JsFuture::from(promise).await {
                        Ok(value) => wasm_bindgen::JsCast::dyn_ref::<js_sys::JsString>(&value)
                            .map_or(Ok(None), |text| {
                                let units = u64::from(text.length());
                                admit_payload_bytes(units, ask.limits())?;
                                let s = String::from(text);
                                admit_payload_bytes(s.len() as u64, ask.limits())?;
                                Ok(Some(TransferPayload::Text(s)))
                            }),
                        Err(refusal) => page.refused_read_payload(&ask, refusal_error(&refusal)),
                    };
                let _ = answer.resolve(outcome);
            });
            return;
        }
        let _ = answer.resolve(page.refused_read_payload(&ask, ClipboardError::Unavailable));
    }

    /// Answered when the browser's promise settles: `Ok` once the system
    /// clipboard holds the text, the refusal otherwise
    /// ([`ClipboardError::Denied`] for a permission), which leaves the page's
    /// own clipboard as it was. A page with no Clipboard API (an insecure
    /// context) keeps the text for itself and answers
    /// [`ClipboardError::ApplicationOnly`] at once.
    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        if write.is_concealed() {
            degraded_once(&self.degraded);
        }
        let (text, extra) = write.into_parts();
        let promise = if extra.is_empty() {
            system_clipboard("writeText").map(|clipboard| clipboard.write_text(&text))
        } else {
            build_web_clipboard_write(&text, &extra)
                .or_else(|| system_clipboard("writeText").map(|c| c.write_text(&text)))
        };
        let pending = self.page.begin_rich(Arc::from(text), extra);
        let Some(promise) = promise else {
            // No system clipboard (an insecure context): the page alone keeps
            // the text, which its own reads answer. A retired owner has
            // nobody left to answer.
            let _ = answer.resolve(
                self.page
                    .settle(pending, Err(ClipboardError::ApplicationOnly)),
            );
            return;
        };
        let page = Rc::clone(&self.page);
        wasm_bindgen_futures::spawn_local(async move {
            let written = match JsFuture::from(promise).await {
                Ok(_) => Ok(()),
                Err(refusal) => {
                    tracing::debug!(?refusal, "the browser refused a clipboard write");
                    Err(refusal_error(&refusal))
                }
            };
            let _ = answer.resolve(page.settle(pending, written));
        });
    }

    /// The Clipboard API has no way to mark an entry: a concealed write is
    /// an ordinary one, kept by whatever clipboard history the system has.
    fn concealment(&self) -> Concealment {
        Concealment::Unavailable
    }

    /// The Clipboard API can neither tell whether the clipboard still holds
    /// an entry without reading it (a read the browser may refuse or prompt
    /// for, and a later copy of the same text reads alike) nor clear it but
    /// by a write that replaces whatever is there: an expiring write is a
    /// concealed one that stays until something replaces it.
    fn expiry_clearing(&self) -> ExpiryClearing {
        ExpiryClearing::Unavailable
    }

    fn clear_expired(&self, _entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        // A retired owner has nobody left to answer.
        let _ = answer.resolve(ExpiredClear::Unsupported);
    }

    fn clear_expired_before_exit(&self, _within: std::time::Duration) -> ExpiredClear {
        ExpiredClear::Unsupported
    }
}

/// Warn, once per clipboard and in a debug build, that a concealed write was
/// written as an ordinary one (ADR-0152 §6).
fn degraded_once(degraded: &Cell<bool>) {
    if cfg!(debug_assertions) && !degraded.replace(true) {
        tracing::warn!(
            "a concealed clipboard write is an ordinary one on the web: \
             the Clipboard API cannot keep it out of the clipboard's history"
        );
    }
}

/// Why the browser refused a read: a `NotAllowedError` is the user's or the
/// page's permission (no gesture, a denied prompt, a document without focus).
fn refusal_error(refusal: &wasm_bindgen::JsValue) -> ClipboardError {
    let exception = js_sys::Reflect::get(refusal, &wasm_bindgen::JsValue::from_str("name"))
        .ok()
        .and_then(|name| name.as_string())
        .map_or(flui_platform::BrowserException::Other, |name| {
            flui_platform::BrowserException::from_name(&name)
        });
    refusal_from_exception(exception)
}

/// The error the browser's exception stands for.
fn refusal_from_exception(exception: flui_platform::BrowserException) -> ClipboardError {
    use flui_platform::BrowserException;
    match exception {
        BrowserException::NotAllowed | BrowserException::Security => ClipboardError::Denied,
        _ => ClipboardError::Unavailable,
    }
}

/// Map a [`ClipboardFormat`] to the MIME type name used by the Web Async
/// Clipboard API (`ClipboardItem`).
fn web_mime_for_format(fmt: &ClipboardFormat) -> Option<String> {
    match fmt {
        ClipboardFormat::Text => Some("text/plain".to_owned()),
        ClipboardFormat::Html => Some("text/html".to_owned()),
        ClipboardFormat::Media(mime) => Some(web_mime_for_custom(mime.as_str())),
        _ => None,
    }
}

/// W3C Async Clipboard API prefixes non-standard custom MIME types with `"web "`.
fn web_mime_for_custom(mime: &str) -> String {
    match mime {
        "text/plain" | "text/html" | "image/png" => mime.to_owned(),
        other if other.starts_with("web ") => other.to_owned(),
        other => format!("web {other}"),
    }
}

/// Read the first matching format from a `ClipboardItem[]` array returned by
/// `navigator.clipboard.read()`, checking `Blob::size` against `ask.limits()`
/// before copying bytes into Rust.
async fn read_web_clipboard_items(
    items_val: &wasm_bindgen::JsValue,
    ask: &ClipboardAsk,
) -> ClipboardPayloadRead {
    use wasm_bindgen::{JsCast, JsValue};

    let items = js_sys::Array::from(items_val);
    if items.length() == 0 {
        return Ok(None);
    }
    let item = items.get(0);
    let types_val = js_sys::Reflect::get(&item, &JsValue::from_str("types"))
        .map_err(|_| ClipboardError::Unavailable)?;
    let types: Vec<String> = js_sys::Array::from(&types_val)
        .iter()
        .filter_map(|v| v.as_string())
        .collect();
    let get_type = js_sys::Reflect::get(&item, &JsValue::from_str("getType"))
        .ok()
        .and_then(|v| v.dyn_into::<js_sys::Function>().ok());
    let Some(get_type) = get_type else {
        return Ok(None);
    };

    for fmt in ask.formats() {
        let Some(target) = web_mime_for_format(fmt) else {
            continue;
        };
        if !types.iter().any(|t| t == &target) {
            continue;
        }
        let promise_val = get_type
            .call1(&item, &JsValue::from_str(&target))
            .map_err(|_| ClipboardError::Unavailable)?;
        let promise: js_sys::Promise = promise_val
            .dyn_into()
            .map_err(|_| ClipboardError::Unavailable)?;
        let blob_val = JsFuture::from(promise)
            .await
            .map_err(|e| refusal_error(&e))?;
        let blob: web_sys::Blob = blob_val.dyn_into().map_err(|_| ClipboardError::Malformed)?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Blob.size is a non-negative integer byte count in f64"
        )]
        let declared = blob.size().max(0.0) as u64;
        admit_payload_bytes(declared, ask.limits())?;

        match fmt {
            ClipboardFormat::Text => {
                let text_val = JsFuture::from(blob.text())
                    .await
                    .map_err(|e| refusal_error(&e))?;
                let text = text_val.as_string().ok_or(ClipboardError::Malformed)?;
                admit_payload_bytes(text.len() as u64, ask.limits())?;
                return Ok(Some(TransferPayload::Text(text)));
            }
            ClipboardFormat::Html => {
                let html_val = JsFuture::from(blob.text())
                    .await
                    .map_err(|e| refusal_error(&e))?;
                let html = html_val.as_string().ok_or(ClipboardError::Malformed)?;
                admit_payload_bytes(html.len() as u64, ask.limits())?;
                return Ok(Some(TransferPayload::Html(html)));
            }
            ClipboardFormat::Media(mime) => {
                let buf_val = JsFuture::from(blob.array_buffer())
                    .await
                    .map_err(|e| refusal_error(&e))?;
                let array = js_sys::Uint8Array::new(&buf_val);
                let len = u64::from(array.byte_length());
                admit_payload_bytes(len, ask.limits())?;
                let bytes = Arc::<[u8]>::from(array.to_vec());
                return Ok(Some(TransferPayload::Custom {
                    mime: mime.clone(),
                    bytes,
                }));
            }
            _ => {}
        }
    }
    Ok(None)
}

/// Build a `navigator.clipboard.write([new ClipboardItem(...)])` promise for a
/// multi-format write, returning `None` if `ClipboardItem` or `clipboard.write`
/// is unavailable in the browser.
fn build_web_clipboard_write(text: &str, extra: &[TransferPayload]) -> Option<js_sys::Promise> {
    use wasm_bindgen::{JsCast, JsValue};

    let clipboard = system_clipboard("write")?;
    let window = web_sys::window()?;
    let ctor: js_sys::Function = js_sys::Reflect::get(&window, &JsValue::from_str("ClipboardItem"))
        .ok()?
        .dyn_into()
        .ok()?;
    let dict = js_sys::Object::new();

    let blob_ctor: js_sys::Function = js_sys::Reflect::get(&window, &JsValue::from_str("Blob"))
        .ok()?
        .dyn_into()
        .ok()?;
    let make_blob = |bytes: &[u8], mime: &str| -> Option<JsValue> {
        let arr = js_sys::Uint8Array::from(bytes);
        let parts = js_sys::Array::of1(&arr);
        let opts = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&opts, &JsValue::from_str("type"), &JsValue::from_str(mime));
        let blob_args = js_sys::Array::of2(&parts, &opts);
        js_sys::Reflect::construct(&blob_ctor, &blob_args).ok()
    };

    let text_blob = make_blob(text.as_bytes(), "text/plain")?;
    let _ = js_sys::Reflect::set(&dict, &JsValue::from_str("text/plain"), &text_blob);

    for payload in extra {
        match payload {
            TransferPayload::Text(t) => {
                if let Some(blob) = make_blob(t.as_bytes(), "text/plain") {
                    let _ = js_sys::Reflect::set(&dict, &JsValue::from_str("text/plain"), &blob);
                }
            }
            TransferPayload::Html(html) => {
                if let Some(blob) = make_blob(html.as_bytes(), "text/html") {
                    let _ = js_sys::Reflect::set(&dict, &JsValue::from_str("text/html"), &blob);
                }
            }
            TransferPayload::Custom { mime, bytes } => {
                let web_mime = web_mime_for_custom(mime.as_str());
                if let Some(blob) = make_blob(bytes, &web_mime) {
                    let _ = js_sys::Reflect::set(&dict, &JsValue::from_str(&web_mime), &blob);
                }
            }
        }
    }

    let args = js_sys::Array::of1(&dict);
    let item = js_sys::Reflect::construct(&ctor, &args).ok()?;
    let items = js_sys::Array::of1(&item);
    Some(clipboard.write(&items))
}

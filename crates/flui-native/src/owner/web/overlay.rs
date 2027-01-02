//! What the host lays over a canvas in the page: an element kept over the
//! canvas's drawable box wherever the page puts the canvas, hidden with it
//! (the semantics host, the inputs of the fields a password manager may fill).

use wasm_bindgen::{JsCast as _, prelude::*};
use web_sys::{HtmlCanvasElement, HtmlElement};

/// How far from 1 the canvas's own scale may be before the host takes it:
/// layout rounds a box to a fraction of a pixel.
const SCALE_TOLERANCE: f64 = 1e-3;

/// Put `element`, which is `position: fixed`, over the canvas's drawable box
/// in the viewport, at the canvas's layout size, which the window's CSS
/// pixels are in.
///
/// The drawable box is the client box, inside the canvas's border, as the
/// window's layout size reads it. A transformed ancestor of the canvas
/// (the element's too) makes the element's `fixed` box relative to that
/// ancestor and scales it with the canvas: the element is measured where it
/// landed and moved by the difference, in its own scale. A scale on the
/// canvas alone is the element's own `transform`, from its top left corner.
/// A rotation is not followed.
///
/// # Errors
/// What the browser reports when a style cannot be set.
pub(crate) fn stand_over(canvas: &HtmlCanvasElement, element: &HtmlElement) -> Result<(), JsValue> {
    let style = element.style();
    let landed = canvas.get_bounding_client_rect();
    let width = f64::from(canvas.client_width());
    let height = f64::from(canvas.client_height());
    let ratio = |landed: f64, laid_out: f64| {
        let ratio = landed / laid_out;
        if ratio.is_finite() && ratio > 0.0 {
            ratio
        } else {
            1.0
        }
    };
    // The canvas's whole scale in the viewport, and where its client box
    // starts there.
    let total = (
        ratio(landed.width(), f64::from(canvas.offset_width())),
        ratio(landed.height(), f64::from(canvas.offset_height())),
    );
    let origin = (
        landed.left() + f64::from(canvas.client_left()) * total.0,
        landed.top() + f64::from(canvas.client_top()) * total.1,
    );
    let set = |left: f64, top: f64| {
        for (property, value) in [
            ("left", left),
            ("top", top),
            ("width", width),
            ("height", height),
        ] {
            style.set_property(property, &pixels(value))?;
        }
        Ok::<(), JsValue>(())
    };
    style.remove_property("transform")?;
    set(origin.0, origin.1)?;
    let placed = element.get_bounding_client_rect();
    // The ancestors' scale, which the element shares, and the canvas's own.
    let shared = (ratio(placed.width(), width), ratio(placed.height(), height));
    let own = (total.0 / shared.0, total.1 / shared.1);
    let left = origin.0 + (origin.0 - placed.left()) / shared.0;
    let top = origin.1 + (origin.1 - placed.top()) / shared.1;
    if (left - origin.0).abs() > f64::EPSILON || (top - origin.1).abs() > f64::EPSILON {
        set(left, top)?;
    }
    if (own.0 - 1.0).abs() > SCALE_TOLERANCE || (own.1 - 1.0).abs() > SCALE_TOLERANCE {
        style.set_property("transform-origin", "0 0")?;
        style.set_property("transform", &format!("scale({}, {})", own.0, own.1))?;
    }
    Ok(())
}

/// Whether the canvas is hidden: by its own style, or by an ancestor's
/// `display: none`, which leaves it no box.
pub(crate) fn is_hidden(canvas: &HtmlCanvasElement) -> bool {
    let Some(computed) = canvas
        .owner_document()
        .and_then(|document| document.default_view())
        .and_then(|window| window.get_computed_style(canvas).ok().flatten())
    else {
        return false;
    };
    let read = |property| computed.get_property_value(property).unwrap_or_default();
    read("display") == "none"
        || read("visibility") != "visible"
        || canvas.get_client_rects().length() == 0
}

/// `value` as a CSS length.
pub(crate) fn pixels(value: f64) -> String {
    format!("{value}px")
}

/// A `MutationObserver` on the attributes that can show or hide the canvas,
/// and a `ResizeObserver` on its box, which an ancestor hidden or shown
/// takes away or gives back; both disconnected when dropped.
pub(crate) struct StyleObserver {
    observer: web_sys::MutationObserver,
    resized: web_sys::ResizeObserver,
    _callback: Closure<dyn Fn()>,
}

impl StyleObserver {
    /// # Errors
    /// What the browser reports when an observer cannot be made.
    pub(crate) fn try_new(
        canvas: &HtmlCanvasElement,
        changed: impl Fn() + 'static,
    ) -> Result<Self, JsValue> {
        let callback = Closure::<dyn Fn()>::new(changed);
        let observer = web_sys::MutationObserver::new(callback.as_ref().unchecked_ref())?;
        let options = web_sys::MutationObserverInit::new();
        options.set_attributes(true);
        let filter: js_sys::Array = ["style", "class", "hidden"]
            .into_iter()
            .map(JsValue::from_str)
            .collect();
        options.set_attribute_filter(&filter);
        observer.observe_with_options(canvas, &options)?;
        let resized = match web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()) {
            Ok(resized) => resized,
            Err(error) => {
                observer.disconnect();
                return Err(error);
            }
        };
        resized.observe(canvas);
        Ok(Self {
            observer,
            resized,
            _callback: callback,
        })
    }
}

impl Drop for StyleObserver {
    fn drop(&mut self) {
        self.observer.disconnect();
        self.resized.disconnect();
    }
}

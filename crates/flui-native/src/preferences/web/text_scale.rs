//! The text scale a browser gives a page, which no script API names.
//!
//! Two CSS values carry it, and a browser changes either or both:
//!
//! - `env(preferred-text-scale)`: the system's text scale on a phone, and the
//!   system's times the browser's on a page that opted in
//!   (`<meta name="text-scale" content="scale">`); 1 on other pages. A browser
//!   without it takes the fallback, 1;
//! - the size `font-size: medium` computes to: 16 px times the font size the
//!   reader chose in the browser, and times the system's text scale too on a
//!   page that opted in, rounded to a whole pixel (Chrome 159: 21 px for a
//!   system scale of 1.3).
//!
//! An element of the page as high as the first and as wide as the second
//! ([`Probe`]) is measured for them and watched for a change. The page's own
//! font sizes move neither: `html { font-size: 62.5% }` is the author's unit,
//! not the reader's wish.
//!
//! [`of`] is the rule, which every host checks; [`Probe`] is the element.

#[cfg(target_arch = "wasm32")]
pub(super) use element::Probe;

/// What `font-size: medium` is in CSS pixels for a reader who changed nothing.
const MEDIUM: f64 = 16.0;

/// The probe's height in CSS pixels at a text scale of 1: tall enough that the
/// 1/64 px a browser rounds a box to is not in the scale.
const UNSCALED_HEIGHT: f64 = 1000.0;

/// The text scale of a probe `width` by `height`, as the browser's computed
/// style spells them; `None` where it gives neither, as for an element that
/// is not in the page.
///
/// The height decides where it is not the default. Where both moved, the page
/// opted in and the width has the same scale again, rounded: they are never
/// multiplied.
fn of(width: &str, height: &str) -> Option<f64> {
    let pixels = |length: &str| length.strip_suffix("px")?.parse::<f64>().ok();
    let medium = pixels(width)? / MEDIUM;
    let preferred = pixels(height)? / UNSCALED_HEIGHT;
    Some(if preferred == 1.0 { medium } else { preferred })
}

#[cfg(target_arch = "wasm32")]
mod element {
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use web_sys::{HtmlElement, ResizeObserver, Window};

    use super::UNSCALED_HEIGHT;
    use crate::owner::web::listener::warn_failure;

    /// The probe's style. `!important` and `all` keep the page's own rules off
    /// it; `fixed`, `hidden` and `contain` keep it out of the page's layout,
    /// its paint, its accessibility tree and the pointer's way.
    fn style() -> String {
        format!(
            "all: initial !important; \
             position: fixed !important; \
             inset: 0 auto auto 0 !important; \
             visibility: hidden !important; \
             contain: strict !important; \
             font-size: medium !important; \
             width: 1em !important; \
             height: calc({UNSCALED_HEIGHT}px * env(preferred-text-scale, 1)) !important;"
        )
    }

    /// The element whose size is the text scale, in the page from
    /// [`attach`](Self::attach) until it is dropped.
    pub(in crate::preferences::web) struct Probe {
        window: Window,
        element: HtmlElement,
        /// Reports the element's size as it changes; `None` in a browser
        /// without one, where the scale is read as other notices come.
        observer: Option<ResizeObserver>,
        _changed: Closure<dyn Fn()>,
    }

    impl Probe {
        /// A probe in `window`'s page that calls `changed` after its size
        /// changed, and once as the browser first lays it out; `None` where
        /// the window has no document to put it in.
        pub(in crate::preferences::web) fn attach(
            window: &Window,
            changed: impl Fn() + 'static,
        ) -> Option<Self> {
            let element: HtmlElement = window
                .document()?
                .create_element("div")
                .ok()?
                .dyn_into()
                .ok()?;
            // Set through the object model: a page whose content policy
            // refuses `style` attributes allows this.
            element.style().set_css_text(&style());
            let changed = Closure::<dyn Fn()>::new(changed);
            let observer = match ResizeObserver::new(changed.as_ref().unchecked_ref()) {
                Ok(observer) => {
                    observer.observe(&element);
                    Some(observer)
                }
                Err(error) => {
                    warn_failure(
                        "ResizeObserver unavailable; text scale changes unheard",
                        &error,
                    );
                    None
                }
            };
            Some(Self {
                window: window.clone(),
                element,
                observer,
                _changed: changed,
            })
        }

        /// The text scale the browser gives the page now.
        pub(in crate::preferences::web) fn scale(&self) -> Option<f64> {
            self.connect().ok()?;
            let style = self.window.get_computed_style(&self.element).ok()??;
            super::of(
                &style.get_property_value("width").ok()?,
                &style.get_property_value("height").ok()?,
            )
        }

        /// Put the element in the page, where a script that rewrote the page
        /// may have taken it out. It stands beside the body, which an
        /// application is more likely to replace.
        fn connect(&self) -> Result<(), JsValue> {
            if !self.element.is_connected()
                && let Some(root) = self
                    .window
                    .document()
                    .and_then(|document| document.document_element())
            {
                root.append_child(&self.element)?;
            }
            Ok(())
        }
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            if let Some(observer) = &self.observer {
                observer.disconnect();
            }
            self.element.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::of;

    #[test]
    fn a_probes_size_is_the_readers_text_scale() {
        for (case, width, height, expected) in [
            ("a reader who changed nothing", "16px", "1000px", Some(1.0)),
            ("a font size of the browser's", "20px", "1000px", Some(1.25)),
            ("a smaller one", "12px", "1000px", Some(0.75)),
            ("a phone's text scale", "16px", "1300px", Some(1.3)),
            ("a page that opted in", "21px", "1300px", Some(1.3)),
            ("an element out of the page", "", "", None),
            ("a size that is no length", "auto", "1300px", None),
        ] {
            assert_eq!(of(width, height), expected, "{case}");
        }
    }
}

//! The reader's text scale, which the preference source measures on an element
//! of the page: what the page's own styles do to it, what a change of it
//! wakes, and what is left in the page after the loop.
//!
//! No script can change the browser's font size, so a test changes the
//! element's own size as the browser would.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_native::testing::app;
use flui_native::{OwnerPlatform, Platform, WebPlatform};
use flui_platform::DisplayRevision;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use super::wait;

#[wasm_bindgen(inline_js = r#"
let sheet;
// Rules an author might write, down to a reset that names every element.
export function stylePage() {
    sheet = document.createElement('style');
    sheet.textContent = `
        html { font-size: 62.5% !important; }
        * { width: 3px !important; height: 3px !important; font-size: 3px !important; }`;
    document.head.append(sheet);
}
export function unstylePage() { sheet?.remove(); sheet = undefined; }
// The measured element: the only child of the root beside the head and body.
function probe() {
    return [...document.documentElement.children]
        .find(child => child !== document.head && child !== document.body);
}
export function probes() { return probe() ? 1 : 0; }
export function resizeProbe(side, size) {
    probe().style.setProperty(side, size, 'important');
}
export function removeProbe() { probe().remove(); }
"#)]
extern "C" {
    #[wasm_bindgen(js_name = stylePage)]
    fn style_page();
    #[wasm_bindgen(js_name = unstylePage)]
    fn unstyle_page();
    fn probes() -> u32;
    #[wasm_bindgen(js_name = resizeProbe)]
    fn resize_probe(side: &str, size: &str);
    #[wasm_bindgen(js_name = removeProbe)]
    fn remove_probe();
}

/// A running loop whose turn reads and accepts the preferences, as an
/// application's does.
struct Reader {
    owner: Rc<RefCell<Option<OwnerPlatform>>>,
    /// The text scale each turn read, but for the turns the displays woke.
    scales: Rc<RefCell<Vec<Option<f64>>>>,
}

impl Reader {
    async fn run() -> Self {
        let owner = Rc::new(RefCell::new(None::<OwnerPlatform>));
        let scales = Rc::new(RefCell::new(Vec::new()));
        let (installed, turns) = (Rc::clone(&owner), Rc::clone(&scales));
        // The displays and the text scale the last turn found.
        let found = Cell::new(None::<(DisplayRevision, Option<f64>)>);
        Box::new(WebPlatform::try_new().expect("a browser platform"))
            .run(app::on_ready(move |capability| {
                let owner = Rc::clone(&installed);
                capability.on_wake(Box::new(move || {
                    let owner = owner.borrow();
                    let owner = owner.as_ref().expect("the owner is installed");
                    let values = owner.preferences().expect("the browser answers");
                    owner.preferences_delivered(&values);
                    let displays = owner.display_snapshot().expect("the browser answers");
                    let (revision, scale) = (displays.revision(), values.text_scale());
                    let last = found.replace(Some((revision, scale)));
                    // The loop measures the refresh rate from the page's
                    // frames and wakes the owner with it about half a second
                    // in: a turn that brought new displays alone is theirs.
                    if last.is_some_and(|last| last.0 != revision && last.1 == scale) {
                        return;
                    }
                    turns.borrow_mut().push(scale);
                }));
                installed.replace(Some(capability));
                Ok(())
            }))
            .expect("the browser loop");
        let reader = Self { owner, scales };
        // The browser reports the element once as it lays it out.
        wait(100).await;
        reader
    }

    /// The text scale the last turn read, and how many turns ran since the
    /// last call.
    fn read(&self) -> (Option<f64>, usize) {
        let turns = std::mem::take(&mut *self.scales.borrow_mut());
        (turns.last().copied().flatten(), turns.len())
    }

    async fn quit(self) {
        let proxy = self.owner.borrow().as_ref().expect("the owner").proxy();
        proxy.request_quit().expect("quit");
        wait(50).await;
    }
}

/// The page's own font sizes are the author's units, not the reader's wish:
/// neither a root font size nor a rule for every element moves the scale.
#[wasm_bindgen_test]
async fn a_pages_own_font_size_is_not_the_readers_text_scale() {
    style_page();
    let reader = Reader::run().await;
    let (scale, _) = reader.read();
    unstyle_page();
    assert_eq!(scale, Some(1.0));
    reader.quit().await;
}

/// A change of either size wakes the owner by itself, once, with the new
/// scale: the reader's font size is the width, a phone's text scale the
/// height.
#[wasm_bindgen_test]
async fn a_changed_text_scale_wakes_the_owner() {
    let reader = Reader::run().await;
    assert_eq!(reader.read().0, Some(1.0));
    for (side, size, expected) in [
        ("width", "20px", 1.25),
        ("width", "16px", 1.0),
        ("height", "1300px", 1.3),
    ] {
        resize_probe(side, size);
        wait(100).await;
        assert_eq!(reader.read(), (Some(expected), 1), "{side}: {size}");
    }
    wait(100).await;
    assert_eq!(reader.read().1, 0, "a turn with nothing changed");
    reader.quit().await;
}

/// A script that takes the element out of the page loses no observation: the
/// element is put back, and leaves the page with the loop.
#[wasm_bindgen_test]
async fn the_measured_element_survives_the_page_and_leaves_with_the_loop() {
    let reader = Reader::run().await;
    assert_eq!(probes(), 1);
    remove_probe();
    wait(100).await;
    assert_eq!(reader.read().0, Some(1.0));
    assert_eq!(probes(), 1, "put back");
    reader.quit().await;
    assert_eq!(probes(), 0, "gone with the loop");
}

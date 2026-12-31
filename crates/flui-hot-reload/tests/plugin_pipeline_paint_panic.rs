//! A plugin pipeline is the host of its own render pipeline, so a render object whose paint
//! panics in a plugin frame reaches the plugin through `PluginPipeline::take_paint_panics`
//! while the frame still presents (ADR-0478 §5).

use flui_sdk::geometry::Size;
use flui_sdk::hooks::{PaintPanicSite, TextContextHandle};
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::view::{BuildContext, IntoView, StatelessView, View, element::ElementKind};
use flui_sdk::widgets::CustomPaint;

/// A painter whose paint always panics.
#[derive(Debug)]
struct Boom;

impl CustomPainter for Boom {
    fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {
        panic!("plugin painter failed");
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
}

#[derive(Clone)]
struct Root;

impl StatelessView for Root {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        CustomPaint::new().painter(Boom)
    }
}

impl View for Root {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

/// The first frame presents and its panic is taken once; the next frame, which repaints the
/// root but not the failed painter, presents and reports nothing more, as the failure streak was
/// reported. A pipeline that leaves the reports in its owner hands back none.
#[test]
fn a_plugin_frame_whose_paint_panics_presents_and_hands_the_panic_over_once() {
    let mut pipeline =
        flui_hot_reload::PluginPipeline::mount(Root, TextContextHandle::standalone())
            .expect("a test mounts one plugin pipeline");

    pipeline
        .draw_frame(Size::new(40.0, 30.0))
        .expect("a paint panic fails no plugin frame");
    let taken = pipeline.take_paint_panics();
    assert_eq!(
        taken.panics.len(),
        1,
        "the frame's one paint panic is taken"
    );
    assert_eq!(taken.unreported, 0);
    let panic = &taken.panics[0];
    assert_eq!(panic.site, PaintPanicSite::Paint);
    assert_eq!(
        panic.payload_text.as_deref(),
        Some("plugin painter failed"),
        "the report carries the painter's message"
    );

    pipeline
        .draw_frame(Size::new(40.0, 30.0))
        .expect("the next frame presents too");
    assert!(
        pipeline.take_paint_panics().panics.is_empty(),
        "a streak is reported once"
    );
}

/// The frame `app_plugin!` draws takes the frame's paint panics and writes them where the plugin's
/// platform shows its errors, so none waits in the pipeline after it.
///
/// Fails against a plugin frame that leaves the reports in the owner's queue.
#[test]
fn the_plugin_entry_frame_takes_its_paint_panics() {
    let mut pipeline =
        flui_hot_reload::PluginPipeline::mount(Root, TextContextHandle::standalone())
            .expect("a test mounts one plugin pipeline");
    let _scene = flui_hot_reload::__private_draw_frame(&mut pipeline, 40.0, 30.0);
    let left = pipeline.take_paint_panics();
    assert!(
        left.panics.is_empty() && left.unreported == 0,
        "the entry's frame took the report: {left:?}"
    );
}

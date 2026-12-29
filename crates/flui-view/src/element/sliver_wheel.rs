//! [`SliverWheel`]: a list wheel whose items are built as they turn into reach.

use std::sync::Arc;

use flui_objects::{RenderSliverWheel, WheelConfig};
use flui_rendering::RenderUpdateImpact;
use flui_semantics::SetSize;

use super::lazy_render::LazyMultiBoxRender;
use super::sliver_adaptor::SliverMultiBoxAdaptor;

impl LazyMultiBoxRender for RenderSliverWheel {
    type Config = WheelConfig;

    const KIND: &'static str = "SliverWheel";

    fn create(config: &Self::Config, item_count: usize) -> Self {
        RenderSliverWheel::new(*config, item_count)
    }

    fn update(&mut self, config: &Self::Config) -> RenderUpdateImpact {
        self.set_config(*config)
    }

    fn item_count(&self) -> usize {
        RenderSliverWheel::item_count(self)
    }

    fn set_item_count(&mut self, item_count: usize) -> RenderUpdateImpact {
        RenderSliverWheel::set_item_count(self, item_count)
    }

    fn set_semantic_set(&mut self, set: Option<SetSize>) -> RenderUpdateImpact {
        RenderSliverWheel::set_semantic_set(self, set)
    }

    fn set_collection_label(&mut self, label: Option<&Arc<str>>) -> RenderUpdateImpact {
        RenderSliverWheel::set_collection_label(self, label)
    }
}

/// A lazily built wheel: items of one extent round a cylinder, the one at the scroll offset facing
/// the viewer. It stands alone in its viewport.
pub type SliverWheel = SliverMultiBoxAdaptor<RenderSliverWheel>;

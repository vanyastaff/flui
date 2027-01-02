//! A splice puts what another content holds into the one being built, as recording it there would
//! (ADR-0304 §2).

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{
    BoundaryContent, Chunk, ContentBuilder, ContentVersion, EffectLayer, Entry, SceneNodeId,
    SceneOwner, TransformLayer,
};
use flui_painting::Canvas;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;

/// What the contents of these tests are made of.
struct Parts {
    chunks: [Arc<Chunk>; 5],
    slot: SceneNodeId,
}

impl Parts {
    fn new() -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let version = writer.next_content_version().expect("a version");
        Self {
            chunks: std::array::from_fn(|at| chunk(at + 1, version)),
            slot: writer.mint_node(),
        }
    }

    fn chunk(&self, content: &mut ContentBuilder, at: usize) {
        content.chunk(Arc::clone(&self.chunks[at]));
    }

    /// The entries 1 to 4 of [`Self::content`]: an effect in an effect, with what follows it.
    fn inside(&self, content: &mut ContentBuilder) {
        push(content, 20.0);
        self.chunk(content, 1);
        content.pop_effect();
        self.chunk(content, 2);
        content.slot(self.slot);
    }

    /// An effect around [`Self::inside`], with a chunk after it.
    fn content(&self) -> BoundaryContent {
        let mut content = BoundaryContent::builder();
        push(&mut content, 10.0);
        self.inside(&mut content);
        content.pop_effect();
        self.chunk(&mut content, 3);
        content.finish()
    }
}

fn chunk(owner: usize, version: ContentVersion) -> Arc<Chunk> {
    let mut canvas = Canvas::new();
    let rect = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
    canvas.draw_rect(rect, &Paint::fill(Color::RED));
    Arc::new(Chunk::new(
        RenderId::new(owner),
        0,
        version,
        canvas.finish(),
    ))
}

/// Opens an effect that moves by `dx`, of an owner of its own.
fn push(content: &mut ContentBuilder, dx: f64) {
    let layer = TransformLayer::at_rest(Matrix4::translation(dx, 0.0, 0.0));
    content.push_effect(EffectLayer::from(layer), RenderId::new(dx as usize), 0);
}

/// Every entry with the layer it holds, and the whole content for what is derived of them.
fn told(content: &BoundaryContent) -> (Vec<String>, String) {
    let layers: Vec<_> = content.effect_layers().collect();
    let entries = content.entries().iter().enumerate().map(|(at, entry)| {
        let layer = layers.iter().find(|(entry, _)| entry.get() == at);
        format!("{entry:?} {:?}", layer.map(|(_, layer)| layer))
    });
    (entries.collect(), format!("{content:?}"))
}

/// The entries of a splice stand under the effect open around it, each effect with its layer, and
/// share their chunks with the content they come from.
#[test]
fn a_splice_adds_what_recording_it_there_would() {
    let parts = Parts::new();
    let from = parts.content();
    let around = |inside: &dyn Fn(&mut ContentBuilder)| {
        let mut content = BoundaryContent::builder();
        parts.chunk(&mut content, 4);
        push(&mut content, 30.0);
        inside(&mut content);
        content.pop_effect();
        content.finish()
    };
    let recorded = around(&|content| parts.inside(content));
    let spliced = around(&|content| content.splice(&from, 1..5));
    assert_eq!(told(&spliced), told(&recorded));
    let chunk = spliced.entries().iter().find_map(|entry| match entry {
        Entry::Chunk { chunk, .. } if chunk.owner() == RenderId::new(3) => Some(chunk),
        _ => None,
    });
    assert!(Arc::ptr_eq(chunk.expect("it was taken"), &parts.chunks[2]));
}

/// A splice at the top of a content, of a whole content or of nothing, and what is recorded after it.
#[test]
fn a_splice_at_the_top_is_what_it_was_and_the_recording_goes_on() {
    let parts = Parts::new();
    let from = parts.content();
    let mut spliced = BoundaryContent::builder();
    spliced.splice(&from, 2..2);
    assert!(spliced.entries().is_empty());
    spliced.splice(&from, 0..6);
    let mut recorded = BoundaryContent::builder();
    push(&mut recorded, 10.0);
    parts.inside(&mut recorded);
    recorded.pop_effect();
    parts.chunk(&mut recorded, 3);
    for content in [&mut spliced, &mut recorded] {
        push(content, 30.0);
        parts.chunk(content, 4);
        content.pop_effect();
    }
    assert_eq!(told(&spliced.finish()), told(&recorded.finish()));
}

/// A range that ends inside an effect, or that holds what stands beside the effect with a part of
/// what is in it, is no run of siblings.
#[cfg(debug_assertions)]
#[test]
fn a_splice_refuses_a_part_of_an_effect() {
    let parts = Parts::new();
    let from = parts.content();
    for (range, says) in [
        (0..3, "a splice takes whole scopes"),
        (3..6, "a splice takes the children of one parent"),
    ] {
        let refused = flui_foundation::panic::catch(|| {
            BoundaryContent::builder().splice(&from, range);
        });
        let refused = refused.expect_err("it is no run of siblings");
        let message = refused.text().unwrap_or_default();
        assert!(message.contains(says), "{message:?}");
    }
}

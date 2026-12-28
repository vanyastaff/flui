//! What a development agent costs the frame of a large window.
//!
//! The question: how long the owner of a window of 9,981 nodes spends on a parked wait after
//! a frame that changed one of them, on the same wait when nothing changed, on one search for an
//! element and on naming one by a locator, against the budget of a frame.
//!
//! The tree is a scrolling page's: sections of rows, each row a container the outline lifts over a
//! named button and a text, so depth and lifting are in the numbers.

use std::hint::black_box;
use std::rc::Rc;

use criterion::{Criterion, criterion_group, criterion_main};
use flui_foundation::geometry::{DevicePixelRatio, Rect};
use flui_foundation::{RenderId, SemanticsId};
use flui_protocol::locator::{LocateParams, Locator};
use flui_protocol::tree::WindowId;
use flui_protocol::wait::Condition;
use flui_semantics::{
    EventSet, InputCounts, Placement, SemanticsNode, SemanticsOwner, SemanticsRole, WaitFacts,
    Watch,
};

const SECTIONS: u32 = 20;
const ROWS: u32 = 166;

/// The window: 9,981 nodes, of which an agent sees 6,661, the rows lifted out. With it the text
/// whose label a frame changes, the last one.
fn window() -> (SemanticsOwner, SemanticsId) {
    let mut owner = SemanticsOwner::new(Rc::new(|_| {}));
    let mut index = 0;
    let mut insert = |owner: &mut SemanticsOwner,
                      parent: Option<SemanticsId>,
                      describe: &dyn Fn(&mut SemanticsNode, u32)| {
        let mut node = SemanticsNode::new().with_source_render_id(RenderId::new_gen(
            index,
            flui_foundation::generation::Generation::FIRST,
        ));
        node.set_rect(Rect::from_xywh(0.0, 0.0, 400.0, 300.0));
        describe(&mut node, index);
        index += 1;
        let id = owner.insert(node);
        if let Some(parent) = parent {
            owner.add_child(parent, id);
        }
        id
    };
    let root = insert(&mut owner, None, &|node, _| {
        node.config_mut().set_label("App");
    });
    let mut changes = root;
    for _ in 0..SECTIONS {
        let section = insert(&mut owner, Some(root), &|node, index| {
            node.config_mut().set_label(format!("Section {index}"));
        });
        for _ in 0..ROWS {
            let row = insert(&mut owner, Some(section), &|_, _| {});
            insert(&mut owner, Some(row), &|node, index| {
                node.config_mut().set_role(SemanticsRole::Button);
                node.config_mut().set_label(format!("Open {index}"));
                node.config_mut().set_identifier(format!("open-{index}"));
            });
            changes = insert(&mut owner, Some(row), &|node, index| {
                node.config_mut().set_label(format!("Row {index}"));
            });
        }
    }
    owner.set_root(Some(root));
    owner.flush();
    (owner, changes)
}

fn agent_read(c: &mut Criterion) {
    let placement = Placement::new(
        DevicePixelRatio::try_new(1.0).expect("a ratio"),
        WindowId::nth(1).expect("a window"),
    );
    let facts = WaitFacts {
        frames: 0,
        settled: false,
        events: EventSet::EMPTY,
        input: InputCounts::NONE,
        dialog: false,
    };
    let (mut owner, changes) = window();
    let mut group = c.benchmark_group("agent_read");
    group.sample_size(20);

    let mut tick = 0_u64;
    let mut frame = |owner: &mut SemanticsOwner| {
        tick += 1;
        owner
            .get_mut(changes)
            .expect("the text")
            .config_mut()
            .set_label(format!("Row {tick}"));
        owner.mark_dirty(changes);
        assert_eq!(owner.flush(), 1, "one node changed");
    };
    group.bench_function("frame_alone", |b| b.iter(|| frame(&mut owner)));
    for (name, locator) in [
        ("wait_identifier", Locator::identifier("done")),
        ("wait_name", Locator::named("Done")),
    ] {
        let mut watch = Watch::new(Condition::Appears(locator));
        let mut parked = |owner: &SemanticsOwner| {
            let holds = watch.holds(Some(owner), facts, placement);
            assert!(!holds, "no element of the window is called so");
        };
        group.bench_function(format!("{name}/after_a_frame"), |b| {
            b.iter(|| {
                frame(&mut owner);
                parked(&owner);
            });
        });
        group.bench_function(format!("{name}/unchanged"), |b| b.iter(|| parked(&owner)));
    }
    // The first row's button of the section in the middle.
    let middle = 1 + SECTIONS / 2 * (1 + 3 * ROWS) + 2;
    let one = LocateParams::new(Locator::identifier(format!("open-{middle}")));
    group.bench_function("locate", |b| {
        b.iter(|| {
            let found = owner.locate_wire(&one, placement).expect("a tree");
            assert_eq!(found.matches.len(), 1, "one button is called so");
            black_box(found)
        });
    });
    let handle = owner.locate_wire(&one, placement).expect("a tree").matches[0].element;
    group.bench_function("derive_locator", |b| {
        b.iter(|| {
            let derived = owner
                .derive_locator_wire(handle, placement)
                .expect("a button");
            assert_eq!(derived.locator, one.locator, "its identifier names it");
            black_box(derived)
        });
    });
    group.finish();
}

criterion_group!(benches, agent_read);
criterion_main!(benches);

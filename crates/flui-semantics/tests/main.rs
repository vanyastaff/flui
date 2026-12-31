//! The flui-semantics integration tests, one `semantics_it` binary: each file
//! is a module of it.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
#[path = "absorb.rs"]
mod absorb;
#[path = "actionability.rs"]
mod actionability;
#[path = "agent_tree.rs"]
mod agent_tree;
#[path = "announce.rs"]
mod announce;
#[path = "arguments.rs"]
mod arguments;
#[path = "assistive_focus.rs"]
mod assistive_focus;
#[path = "audit.rs"]
mod audit;
#[path = "delta.rs"]
mod delta;
#[path = "derive.rs"]
mod derive;
#[path = "dirty_room.rs"]
mod dirty_room;
#[path = "fixture.rs"]
mod fixture;
mod gestures;
#[path = "identifier.rs"]
mod identifier;
#[path = "identity_source.rs"]
mod identity_source;
#[path = "incremental_flush.rs"]
mod incremental_flush;
#[path = "inspect.rs"]
mod inspect;
#[path = "kept_nodes.rs"]
mod kept_nodes;
mod language;
#[path = "locate.rs"]
mod locate;
#[path = "moved_content.rs"]
mod moved_content;
#[path = "reading_order.rs"]
mod reading_order;
#[path = "route_change.rs"]
mod route_change;
#[path = "text_runs.rs"]
mod text_runs;
#[path = "tree_defects.rs"]
mod tree_defects;
#[path = "wait.rs"]
mod wait;

#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

//! A render tree leases a seal, which can be refused, so no `Default` builds one (ADR-0548 §3).

use flui_rendering::storage::RenderTree;

fn main() {
    let _tree: RenderTree = Default::default();
}

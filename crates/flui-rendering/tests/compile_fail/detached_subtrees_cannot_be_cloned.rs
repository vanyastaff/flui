//! A detached-subtrees token is linear: it cannot be cloned.

fn main() {
    use flui_rendering::pipeline::DetachedRenderSubtrees;
    fn duplicate(token: DetachedRenderSubtrees) {
        let _duplicate = token.clone();
    }
}

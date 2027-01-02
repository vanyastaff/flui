//! Elements that left the tree wait in the binding until they are freed, a parent before its
//! children, a child kept back under a global key included (ADR-0541 §2, §5).

use std::cell::RefCell;
use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::panic::payload_text;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_view::__runtime::WidgetsBinding;
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, LifecycleContext, RebuildHandle, RebuildReason,
    StatefulView, StatelessView, ViewExt as _, ViewState,
};

use crate::global_key_duplication::Leaf;

type Log = Rc<RefCell<Vec<&'static str>>>;

/// Pushes its name when it drops, and panics with it if the name says so.
struct Dropped(Log, &'static str);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.borrow_mut().push(self.1);
        assert!(self.1 != "panics", "{}", self.1);
    }
}

/// Holds a value, and the view under it, which it shares with that view's element.
#[derive(Clone, StatelessView)]
struct Row {
    _held: Rc<Dropped>,
    child: BoxedView,
}

impl Row {
    fn new(log: &Log, name: &'static str, child: BoxedView) -> Self {
        Self {
            _held: Rc::new(Dropped(Rc::clone(log), name)),
            child,
        }
    }
}

impl StatelessView for Row {
    fn build(&self, _: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// A view that waits for the end of its frame when it leaves the tree.
#[derive(Clone, StatefulView)]
struct Keyed {
    #[view(key)]
    key: GlobalKey<KeyedState>,
    _held: Rc<Dropped>,
}

struct KeyedState;

impl StatefulView for Keyed {
    type State = KeyedState;

    fn create_state(&self, _: &dyn LifecycleContext) -> KeyedState {
        KeyedState
    }
}

impl ViewState<Keyed> for KeyedState {
    fn build(&self, _: &Keyed, _: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

/// Shows its content, which the test replaces.
#[derive(Clone, StatefulView)]
struct Root {
    content: Rc<RefCell<BoxedView>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

struct RootState;

impl StatefulView for Root {
    type State = RootState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RootState {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        RootState
    }
}

impl ViewState<Root> for RootState {
    fn build(&self, view: &Root, _: &dyn BuildContext) -> impl IntoView {
        view.content.borrow().clone()
    }
}

struct MountedRoot {
    binding: WidgetsBinding,
    root: Root,
}

impl MountedRoot {
    fn new(content: BoxedView) -> Self {
        let binding = WidgetsBinding::new();
        binding.set_pipeline_owner(PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        )));
        let root = Root {
            content: Rc::new(RefCell::new(content)),
            rebuild: Rc::default(),
        };
        binding
            .attach_root_widget(&root)
            .expect("a fresh binding takes a root");
        binding.draw_frame();
        Self { binding, root }
    }

    /// Shows `content` in the next frame, which takes away what was shown.
    fn show(&self, content: BoxedView) {
        drop(self.root.content.replace(content));
        let rebuild = self.root.rebuild.borrow().clone();
        rebuild
            .expect("the root is mounted")
            .schedule(RebuildReason::StateChange);
        self.binding.draw_frame();
    }

    /// Frees one element, none of which panics, and answers how many still wait.
    fn free_one(&self) -> usize {
        let freed = self.binding.free_retired(NonZeroUsize::MIN, &mut |_, _| {
            unreachable!("no destructor panics")
        });
        assert_eq!(freed, 1);
        self.binding
            .retired_count()
            .expect("the tree is not borrowed")
    }
}

/// The parent of a kept back child is freed before it, and both before what an earlier frame
/// removed; each destroys its own value and no other's.
#[test]
fn a_kept_back_child_is_freed_after_its_parent_and_before_an_older_frame() {
    let log = Log::default();
    let mounted_root = MountedRoot::new(Row::new(&log, "older", Leaf.boxed()).boxed());
    let kept = Keyed {
        key: GlobalKey::new(),
        _held: Rc::new(Dropped(Rc::clone(&log), "kept back")),
    };
    // Another type at the root's child, so the row there leaves the tree.
    mounted_root.show(Leaf.boxed());
    mounted_root.show(Row::new(&log, "parent", kept.boxed()).boxed());
    mounted_root.show(Leaf.boxed());
    assert!(log.borrow().is_empty(), "nothing is freed by the frames");

    let mut steps = Vec::new();
    loop {
        let waiting = mounted_root.free_one();
        steps.extend(log.borrow_mut().drain(..).map(|name| (name, waiting)));
        if waiting == 0 {
            break;
        }
    }
    // Under each name stands a leaf, and one more stood between the rows.
    assert_eq!(steps, [("parent", 5), ("kept back", 4), ("older", 1)]);
}

/// A destructor that panics is told by the view it came from and keeps no other from running.
#[test]
fn a_destructor_that_panics_is_told_and_the_rest_is_freed() {
    let log = Log::default();
    let under = Row::new(&log, "child", Leaf.boxed()).boxed();
    let mounted_root = MountedRoot::new(Row::new(&log, "panics", under).boxed());
    mounted_root.show(Leaf.boxed());

    let mut told = Vec::new();
    let freed = mounted_root
        .binding
        .free_retired(NonZeroUsize::MAX, &mut |view, panic| {
            let message = payload_text(panic.payload()).map(str::to_owned);
            told.push((view, message));
        });
    assert_eq!(freed, 3, "the two rows and the leaf");
    assert_eq!(mounted_root.binding.retired_count(), Some(0));
    assert_eq!(*log.borrow(), ["panics", "child"]);
    let [(view, message)] = &told[..] else {
        panic!("one panic is told: {told:?}");
    };
    assert!(view.ends_with("Row"), "{view}");
    assert_eq!(message.as_deref(), Some("panics"));
}

/// The root takes its render objects out of the tree when it is detached.
#[test]
fn a_detached_root_leaves_no_render_object() {
    let mounted_root = MountedRoot::new(Leaf.boxed());
    let pipeline = mounted_root
        .binding
        .pipeline_owner()
        .expect("the binding has one");
    assert!(pipeline.with(|owner| owner.root_id().is_some()));
    mounted_root.binding.detach_root_widget();
    assert_eq!(pipeline.with(|owner| owner.render_tree().len()), 0);
    assert_eq!(pipeline.with(PipelineOwner::root_id), None);
}

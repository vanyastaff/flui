//! What a lazy sliver keeps when a panic stops the pass that builds and evicts its children: every
//! child that is still in the tree, and the work it did not come to, which the next frame does
//! without being asked again.

use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::ElementId;
use flui_foundation::geometry::Size;
use flui_foundation::panic::payload_text;
use flui_objects::{RenderConstrainedBox, RenderSizedBox};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::LifecycleHook;
use flui_view::element::SliverList;
use flui_view::{BoxedView, ErrorView, FrameworkError, GlobalKey, RenderView, View, ViewExt};

use crate::failed_inserts::{FailsToPush, Guarded, no_error_view};
use crate::first_build::{Channel, FailsToMount, KeepsValue, PanicsWhenDropped, Row, Switches};
use crate::interrupted_reconcile::FailsAndArmsTheWake;
use crate::lazy_update_containment::{ITEM_EXTENT, LazyList, LazyViewport};
use crate::panicking_subscriber::with_a_subscriber_that_fails_at;

/// An item over `child` that logs its index each time it takes a new view.
#[derive(Clone)]
struct Item {
    index: usize,
    updated: Rc<RefCell<Vec<usize>>>,
    child: Option<BoxedView>,
}

impl RenderView for Item {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::new(None, Some(ITEM_EXTENT))
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        self.updated.borrow_mut().push(self.index);
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        self.child.is_some()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        if let Some(child) = &self.child {
            visitor(child);
        }
    }
}

impl View for Item {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A list of `count` items made by `item`.
pub(crate) fn list_of(count: usize, item: impl Fn(usize) -> BoxedView + 'static) -> SliverList {
    SliverList::new(
        count,
        ITEM_EXTENT,
        Rc::new(move |index| (index < count).then(|| item(index))),
    )
}

/// A viewport over `count` items made by `item`.
pub(crate) fn viewport(count: usize, item: impl Fn(usize) -> BoxedView + 'static) -> LazyViewport {
    LazyViewport {
        pixels: 0.0,
        slivers: vec![list_of(count, item)],
    }
}

/// The message of the panic that leaves `frame`.
#[track_caller]
fn failure(frame: impl FnOnce()) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(frame))
        .expect_err("the panic goes on");
    payload_text(payload.as_ref())
        .expect("a panic with a message")
        .to_owned()
}

fn standing(list: &LazyList) -> Vec<(usize, ElementId)> {
    let residents = list.residents();
    residents
        .into_iter()
        .map(|(index, id, _)| (index, id))
        .collect()
}

/// A refresh that stops at a resident is owed until every resident has taken the new view: the
/// next frame repeats it, though the list has got no other delegate since.
#[test]
fn a_refresh_that_stops_is_done_again_by_the_next_frame() {
    let updated = Rc::new(RefCell::new(Vec::new()));
    let item = {
        let updated = Rc::clone(&updated);
        move |index| {
            Item {
                index,
                updated: Rc::clone(&updated),
                child: None,
            }
            .boxed()
        }
    };
    let mut list = LazyList::over(&viewport(4, item.clone()));
    list.owner.capabilities_mut().error_view_builder = Some(no_error_view);
    let before = standing(&list);
    assert_eq!(before.len(), 4);
    updated.borrow_mut().clear();

    // The item at index 1 becomes one of another type, which cannot be mounted.
    let fails = Rc::new(Cell::new(true));
    let refreshed = viewport(4, {
        let fails = Rc::clone(&fails);
        move |index| {
            if index == 1 {
                FailsToMount {
                    fails: Rc::clone(&fails),
                    _guard: Rc::new(PanicsWhenDropped {
                        armed: Rc::default(),
                    }),
                }
                .boxed()
            } else {
                item(index)
            }
        }
    });
    let error = "the error view cannot be made";
    assert_eq!(failure(|| list.show(&refreshed)), error);
    assert_eq!(standing(&list), [before[0], before[2], before[3]]);
    assert_eq!(failure(|| list.run_frame()), error);
    assert_eq!(standing(&list), [before[0], before[2], before[3]]);

    fails.set(false);
    list.run_frame();

    let after = standing(&list);
    assert_eq!(
        [after[0], after[2], after[3]],
        [before[0], before[2], before[3]]
    );
    assert_eq!(after[1].0, 1);
    let mut updated = updated.borrow().clone();
    updated.sort_unstable();
    updated.dedup();
    assert_eq!(
        updated,
        [0, 2, 3],
        "each resident took the new delegate's view"
    );
}

/// A resident whose state panics as the band leaves it behind is gone, and its index is built again
/// when the band comes back.
#[test]
fn an_eviction_that_panics_leaves_its_index_to_the_item() {
    const EVICTED: usize = 20;
    let armed = Rc::new(Cell::new(false));
    let mut list = LazyList::over(&viewport(60, {
        let armed = Rc::clone(&armed);
        move |index| {
            let armed = if index == EVICTED {
                Rc::clone(&armed)
            } else {
                Rc::default()
            };
            let child = Guarded {
                key: None,
                fails: Rc::default(),
                armed,
            };
            Item {
                index,
                updated: Rc::default(),
                child: Some(child.boxed()),
            }
            .boxed()
        }
    }));
    let height = |list: &mut LazyList, height: f64| {
        list.pipeline.with_mut(|pipeline| {
            pipeline.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, height))));
        });
    };
    let at = |list: &LazyList| {
        standing(list)
            .into_iter()
            .find(|(index, _)| *index == EVICTED)
    };
    let evicted = at(&list).expect("the band reaches the item").1;

    armed.set(true);
    height(&mut list, 20.0);
    assert_eq!(failure(|| list.run_frame()), "the view cannot be dropped");
    assert!(
        list.tree.get(evicted).is_none(),
        "the resident left the tree"
    );

    height(&mut list, 200.0);
    list.run_frame();

    let (_, mounted) = at(&list).expect("the band reaches the item again");
    assert_ne!(mounted, evicted);
    assert!(list.owner.take_recovered_panics().is_empty());
}

/// A keyed resident of a list that left the page waits for a parent to take it, and is dropped in
/// the lazy service of that frame, which has no list to serve: what its destructor raises goes on
/// all the same.
#[test]
fn a_panic_of_a_list_that_left_goes_on_from_a_service_with_nothing_to_do() {
    let armed = Rc::new(Cell::new(false));
    let keys: [GlobalKey<_>; 3] = std::array::from_fn(|_| GlobalKey::new());
    let mut list = LazyList::over(&viewport(3, {
        let armed = Rc::clone(&armed);
        move |index| {
            let guarded = Guarded {
                key: Some(keys[index].clone()),
                fails: Rc::default(),
                armed: Rc::clone(&armed),
            };
            guarded.boxed()
        }
    }));
    let residents = standing(&list);
    assert_eq!(residents.len(), 3);

    armed.set(true);
    let empty = LazyViewport {
        pixels: 0.0,
        slivers: vec![],
    };
    assert_eq!(failure(|| list.show(&empty)), "the view cannot be dropped");
    for (index, resident) in residents {
        assert!(list.tree.get(resident).is_none(), "{index}");
    }
    list.run_frame();
}

/// A resident that fails, and whose state panics as it leaves for that, leaves its index to the
/// error view: the second panic goes no further. It fails as the refresh hands it its new view, or
/// in the rebuild that follows.
#[test]
fn a_failed_resident_that_panics_when_dropped_leaves_its_index_to_the_error_view() {
    const FAILING: usize = 1;
    for in_own_rebuild in [false, true] {
        let fails = Rc::new(Cell::new(false));
        let armed = Rc::new(Cell::new(false));
        let delegate = || {
            let (fails, armed) = (Rc::clone(&fails), Rc::clone(&armed));
            viewport(3, move |index| {
                let guarded = |fails: &Rc<Cell<bool>>, armed: &Rc<Cell<bool>>| Guarded {
                    key: None,
                    fails: Rc::clone(fails),
                    armed: Rc::clone(armed),
                };
                if index != FAILING {
                    guarded(&Rc::default(), &Rc::default()).boxed()
                } else if in_own_rebuild {
                    FailsToPush {
                        fails: Rc::clone(&fails),
                        child: guarded(&Rc::default(), &armed).boxed(),
                    }
                    .boxed()
                } else {
                    guarded(&fails, &armed).boxed()
                }
            })
        };
        let mut list = LazyList::over(&delegate());
        let before = standing(&list);

        fails.set(true);
        armed.set(true);
        list.show(&delegate());

        assert!(!armed.get(), "the state was dropped, and panicked");
        let after = list.residents();
        assert_eq!(after.len(), 3);
        assert_eq!((after[0].1, after[2].1), (before[0].1, before[2].1));
        assert_eq!(after[FAILING].2, TypeId::of::<ErrorView>());
        assert!(list.tree.get(before[FAILING].1).is_none());
        let records = list.owner.take_recovered_panics();
        let [record] = &records[..] else {
            panic!("one failed resident, one record: {records:?}");
        };
        assert_eq!(record.hook, LifecycleHook::Update);

        fails.set(false);
        list.show(&delegate());

        let healed = list.residents();
        assert_eq!(healed.len(), 3, "the error view left as the item came back");
        assert_ne!(healed[FAILING].2, TypeId::of::<ErrorView>());
        assert!(list.owner.take_recovered_panics().is_empty());
    }
}

/// The lists after one whose service stops asked for their items in the same layout. Each is laid
/// out again and asks once more, also when the wake of the host that comes with the first mark
/// panics: the panic that stopped the service is the one that goes on.
#[test]
fn a_service_that_stops_leaves_no_other_list_unserved() {
    const LISTS: usize = 3;
    for host_wakes in [true, false] {
        let fails = Rc::new(Cell::new(true));
        let wake_panics = Arc::new(AtomicBool::new(false));
        let lists = |count: usize| {
            let list_at = |place: usize| {
                let failing = FailsAndArmsTheWake {
                    fails: Rc::clone(&fails),
                    wake_panics: Arc::clone(&wake_panics),
                };
                list_of(count, move |index| {
                    if (place, index) == (0, 0) {
                        failing.clone().boxed()
                    } else {
                        Row::default().boxed()
                    }
                })
            };
            LazyViewport {
                pixels: 0.0,
                slivers: (0..LISTS).map(list_at).collect(),
            }
        };
        let mut list = LazyList::over(&lists(0));
        list.owner.capabilities_mut().error_view_builder = Some(no_error_view);
        if !host_wakes {
            let wake_panics = Arc::clone(&wake_panics);
            list.pipeline.with_mut(|pipeline| {
                pipeline.set_on_need_visual_update(move || {
                    assert!(!wake_panics.load(Ordering::Relaxed), "the host cannot wake");
                });
            });
        }

        let error = "the error view cannot be made";
        assert_eq!(failure(|| list.show(&lists(2))), error);

        fails.set(false);
        wake_panics.store(false, Ordering::Relaxed);
        list.run_frame();

        for place in 0..LISTS {
            let residents = list.residents_of(place);
            let indices: Vec<_> = residents.into_iter().map(|(index, ..)| index).collect();
            assert_eq!(
                indices,
                [0, 1],
                "list {place}, the host wakes: {host_wakes}"
            );
        }
    }
}

/// The service tells a subscriber of the requests it took from the layout, and what left the tree
/// under a `GlobalKey` and was not taken back is unmounted after the last one. A subscriber that
/// panics, a state that panics as it is dropped, or both take no request with them: the list has its
/// items by the end of the next frame, and the first panic goes on.
#[test]
fn a_panic_around_the_service_leaves_no_list_without_its_items() {
    for (state_panics, subscriber_panics) in [(true, false), (false, true), (true, true)] {
        let armed = Rc::new(Cell::new(false));
        let rows = |count| list_of(count, |_| Row::default().boxed());
        let leaving = {
            let (armed, key) = (Rc::clone(&armed), GlobalKey::new());
            list_of(1, move |_| {
                Guarded {
                    key: Some(key.clone()),
                    fails: Rc::default(),
                    armed: Rc::clone(&armed),
                }
                .boxed()
            })
        };
        let mut list = LazyList::over(&LazyViewport {
            pixels: 0.0,
            slivers: vec![rows(0), leaving],
        });
        assert_eq!(list.residents_of(1).len(), 1);

        armed.set(state_panics);
        let alone = LazyViewport {
            pixels: 0.0,
            slivers: vec![rows(2)],
        };
        let told = Arc::new(AtomicBool::new(false));
        let told_of_requests = {
            let told = Arc::clone(&told);
            move |message: &str| {
                let of_requests = message.contains("draining lazy-sliver pending buffers");
                told.fetch_or(of_requests, Ordering::Relaxed);
                subscriber_panics && of_requests
            }
        };
        with_a_subscriber_that_fails_at(told_of_requests, || {
            let first = if subscriber_panics {
                "the subscriber fails"
            } else {
                "the view cannot be dropped"
            };
            assert_eq!(failure(|| list.show(&alone)), first);
        });
        assert!(told.load(Ordering::Relaxed), "the requests were taken");
        assert_eq!(list.residents().is_empty(), subscriber_panics);

        list.run_frame();

        let indices: Vec<_> = list.residents().iter().map(|(index, ..)| *index).collect();
        assert_eq!(indices, [0, 1]);
    }
}

/// Gives its child the height of an item, which a list inside an item has to be told.
#[derive(Clone)]
struct AsHighAsAnItem {
    child: BoxedView,
}

impl RenderView for AsHighAsAnItem {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderConstrainedBox>;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        Mounted::new(RenderConstrainedBox::new(BoxConstraints::tight(Size::new(
            100.0,
            ITEM_EXTENT,
        ))))
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl View for AsHighAsAnItem {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A lazy list inside an error view gets no error view for an item its delegate cannot make: one
/// would hold the same list again, and so on without end. The whole error view leaves, the panic
/// goes on, and the next frame asks for the child it stood for.
#[test]
fn a_list_inside_an_error_view_that_fails_takes_the_error_view_out() {
    fn a_list_that_fails(_: &FrameworkError) -> BoxedView {
        AsHighAsAnItem {
            child: viewport(2, |_| panic!("the item of the error view fails")).boxed(),
        }
        .boxed()
    }
    let fails = Rc::new(Cell::new(true));
    let show = |count: usize| {
        let fails = Rc::clone(&fails);
        viewport(count, move |_| {
            FailsToMount {
                fails: Rc::clone(&fails),
                _guard: Rc::new(PanicsWhenDropped {
                    armed: Rc::default(),
                }),
            }
            .boxed()
        })
    };
    let mut list = LazyList::over(&show(0));
    list.owner.capabilities_mut().error_view_builder = Some(a_list_that_fails);
    let elements = list.tree.len();

    assert_eq!(
        failure(|| list.show(&show(1))),
        "the item of the error view fails"
    );
    for _ in 0..2 {
        assert_eq!(list.residents(), [], "the error view left");
        assert_eq!(list.tree.len(), elements, "and nothing of it stays");
        let records = list.owner.take_recovered_panics();
        assert_eq!(records.len(), 1, "the child it stood for: {records:?}");
        assert_eq!(
            failure(|| list.run_frame()),
            "the item of the error view fails"
        );
    }

    fails.set(false);
    list.run_frame();

    assert_eq!(list.residents().len(), 1, "the child stands in its place");
}

/// An error view that stood in a lazy list and fails later, in a build that serves no list, leaves
/// its index to the item: the next frame asks the list for it, though nothing else changed. It
/// leaves whole though the wake of the host that comes with the ask panics as well, and the failure
/// of the error view is the one that goes on.
#[test]
fn an_error_view_that_fails_after_the_service_leaves_its_index_to_the_item() {
    thread_local! {
        /// What the error view shows, and what a wake of the host asks, since the builder of one
        /// captures nothing.
        static SHOWN: Rc<Channel> = Rc::default();
        static WAKE_PANICS: Arc<AtomicBool> = Arc::default();
    }
    for wake_fails in [false, true] {
        let wake_panics = WAKE_PANICS.with(Arc::clone);
        let fails = Rc::new(Cell::new(true));
        let show = |count: usize| {
            let fails = Rc::clone(&fails);
            viewport(count, move |_| {
                FailsToMount {
                    fails: Rc::clone(&fails),
                    _guard: Rc::new(PanicsWhenDropped {
                        armed: Rc::default(),
                    }),
                }
                .boxed()
            })
        };
        let mut list = LazyList::over(&show(0));
        list.owner.capabilities_mut().error_view_builder = Some(|_| {
            Switches {
                channel: SHOWN.with(Rc::clone),
                first: KeepsValue::default().boxed(),
                then: KeepsValue {
                    value: 1,
                    failed: WAKE_PANICS.with(Arc::clone),
                }
                .boxed(),
            }
            .boxed()
        });
        let elements = list.tree.len();
        SHOWN.with(|shown| shown.reset());
        list.show(&show(1));
        assert_eq!(list.residents().len(), 1, "the error view stands");
        let refused = Arc::new(AtomicBool::new(false));
        let (asked, refuses) = (Arc::clone(&wake_panics), Arc::clone(&refused));
        list.pipeline.with_mut(|pipeline| {
            pipeline.set_on_need_visual_update(move || {
                if wake_fails && asked.load(Ordering::Relaxed) {
                    refuses.store(true, Ordering::Relaxed);
                    panic!("the host cannot wake");
                }
            });
        });

        SHOWN.with(|shown| shown.raise());
        assert_eq!(
            failure(|| {
                list.owner.build_scope(&mut list.tree);
            }),
            "the state cannot take the view"
        );
        assert_eq!(refused.load(Ordering::Relaxed), wake_fails);
        assert_eq!(list.residents(), []);
        assert_eq!(list.tree.len(), elements, "nothing of the error view stays");

        wake_panics.store(false, Ordering::Relaxed);
        fails.set(false);
        list.run_frame();
        assert_eq!(list.residents().len(), 1, "the item stands in its place");
    }
}

/// A list whose first build is stopped once its render object stands, by a subscriber that panics,
/// gets its items in the frames after it.
#[test]
fn a_list_whose_first_build_stopped_is_served() {
    let rows = || list_of(2, |_| Row::default().boxed());
    let mut list = LazyList::over(&LazyViewport {
        pixels: 0.0,
        slivers: vec![rows()],
    });
    let first = list.tree.get(list.host).and_then(|node| {
        let render_id = node.element().render_id();
        render_id.map(|id| format!("render_id={:?}", Some(id)))
    });
    let first = first.expect("the first list has a render object");
    // The build of a list ends without a child, and the first list is built again.
    let ends_the_second = move |message: &str| {
        message.contains("build_into_views completed")
            && message.ends_with("=0")
            && !message.contains(&first)
    };
    with_a_subscriber_that_fails_at(ends_the_second, || {
        let both = LazyViewport {
            pixels: 0.0,
            slivers: vec![rows(), rows()],
        };
        assert_eq!(failure(|| list.show(&both)), "the subscriber fails");
    });

    for count in [2, 3] {
        let added = LazyViewport {
            pixels: 0.0,
            slivers: vec![rows(), list_of(count, |_| Row::default().boxed())],
        };
        list.show(&added);
        assert_eq!(list.residents_of(1).len(), count);
    }
}

/// A service that did its work marks its lists for another layout. The wake of the host that comes
/// with the mark may panic, and that panic goes on, as nothing failed before it.
#[test]
fn a_wake_that_panics_after_a_service_goes_on() {
    let wake_panics = Arc::new(AtomicBool::new(false));
    let refresh = |arms: bool| {
        let wake_panics = Arc::clone(&wake_panics);
        viewport(2, move |_| {
            wake_panics.store(arms, Ordering::Relaxed);
            Row::default().boxed()
        })
    };
    let mut list = LazyList::over(&refresh(false));
    let asked = Arc::clone(&wake_panics);
    list.pipeline.with_mut(|pipeline| {
        pipeline.set_on_need_visual_update(move || {
            assert!(!asked.load(Ordering::Relaxed), "the host cannot wake");
        });
    });

    assert_eq!(
        failure(|| list.show(&refresh(true))),
        "the host cannot wake"
    );

    list.show(&refresh(false));
    assert_eq!(list.residents().len(), 2);
}

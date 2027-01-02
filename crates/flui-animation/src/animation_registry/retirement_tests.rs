//! Private registration identity and final registry custody need token access
//! that public controller owners deliberately do not expose.

use super::{AnimationController, AnimationRegistration, AnimationRegistry};
use crate::{Animation, AnimationStatus};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

#[derive(Clone, Copy)]
enum RegistryRemoval {
    Controller,
    Child,
}

struct RegistryRetirementProbe {
    registry: AnimationRegistry,
    registration: Rc<RefCell<Option<AnimationRegistration>>>,
    replacement: Rc<RefCell<Option<(AnimationController, AnimationRegistration)>>>,
    drops: Rc<Cell<usize>>,
    removal: RegistryRemoval,
    panics: bool,
}

impl Drop for RegistryRetirementProbe {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        assert_eq!(
            self.registry.len(),
            1,
            "removed owner is absent during retirement"
        );
        let id = self
            .registration
            .borrow()
            .as_ref()
            .expect("admitted owner")
            .clone();
        match self.removal {
            RegistryRemoval::Controller => self.registry.unregister(&id),
            RegistryRemoval::Child => self.registry.detach_child(&id),
        }
        let fresh = AnimationController::builder(Duration::from_secs(1)).build();
        fresh.forward().expect("retirement registers a fresh run");
        let id = self
            .registry
            .try_register_resuming(&fresh, Duration::ZERO)
            .expect("private token admission");
        *self.replacement.borrow_mut() = Some((fresh, id));
        assert_eq!(
            self.registry.len(),
            2,
            "fresh work admitted during retirement"
        );
        assert!(!self.panics, "registry retirement first");
    }
}

fn registry_retirement_reentry(removal: RegistryRemoval) {
    for panics in [false, true] {
        let registry = AnimationRegistry::new();
        let sibling = AnimationController::builder(Duration::from_secs(1)).build();
        let sibling_id = registry
            .try_register_resuming(&sibling, Duration::ZERO)
            .expect("private token admission");
        sibling.forward().expect("sibling runs");
        let registration = Rc::new(RefCell::new(None));
        let replacement = Rc::new(RefCell::new(None));
        let drops = Rc::new(Cell::new(0));
        let owner = AnimationController::builder(Duration::from_secs(1)).build();
        let probe = RegistryRetirementProbe {
            registry: registry.clone(),
            registration: Rc::clone(&registration),
            replacement: Rc::clone(&replacement),
            drops: Rc::clone(&drops),
            removal,
            panics,
        };
        owner
            .listen_status(std::rc::Rc::new(move |_| {
                let _capture = &probe;
            }))
            .forget();

        let child_order = Rc::new(RefCell::new(Vec::new()));
        let mut sibling_children = Vec::new();
        // Put the removed child between surviving siblings, with two trailing
        // children so an order-changing swap removal would be observable.
        let make_child = |label| {
            let child = AnimationRegistry::new();
            let animation = AnimationController::builder(Duration::from_secs(1)).build();
            let order = Rc::clone(&child_order);
            animation
                .listen_status(std::rc::Rc::new(move |status| {
                    if status == AnimationStatus::ForwardSettled {
                        order.borrow_mut().push(label);
                    }
                }))
                .forget();
            animation.forward().expect("child sibling runs");
            child
                .try_register_resuming(&animation, Duration::ZERO)
                .expect("private token admission");
            child
        };
        let id = match removal {
            RegistryRemoval::Controller => registry
                .try_register_resuming(&owner, Duration::ZERO)
                .expect("private token admission"),
            RegistryRemoval::Child => {
                let before = make_child("before");
                registry
                    .attach_child(&before)
                    .expect("before child admitted");
                sibling_children.push(before);
                let child = AnimationRegistry::new();
                child
                    .try_register_resuming(&owner, Duration::ZERO)
                    .expect("private token admission");
                let id = registry.attach_child(&child).expect("owned child admitted");
                drop(child);
                for label in ["after first", "after second"] {
                    let after = make_child(label);
                    registry.attach_child(&after).expect("after child admitted");
                    sibling_children.push(after);
                }
                id
            }
        };
        drop(owner);
        *registration.borrow_mut() = Some(id.clone());
        assert_eq!(drops.get(), 0, "registry owns the last controller");
        let result = flui_foundation::panic::catch(|| match removal {
            RegistryRemoval::Controller => registry.unregister(&id),
            RegistryRemoval::Child => registry.detach_child(&id),
        });
        if panics {
            let failure = result.expect_err("ordinary retirement failure propagates");
            assert_eq!(failure.text(), Some("registry retirement first"));
            drop(failure);
        } else {
            assert!(result.is_ok());
        }
        assert_eq!(drops.get(), 1, "actual last owner retired once");
        match removal {
            RegistryRemoval::Controller => registry.unregister(&id),
            RegistryRemoval::Child => registry.detach_child(&id),
        }
        assert_eq!(drops.get(), 1, "removal is idempotent");
        let (fresh, fresh_id) = replacement
            .borrow_mut()
            .take()
            .expect("reentrant registration");
        assert_eq!(
            registry.len(),
            2,
            "independent sibling and new registration survive"
        );
        registry.tick_all(
            &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.0)),
        );
        registry.tick_all(
            &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.0)),
        );
        assert_eq!(
            sibling.value(),
            1.0,
            "sibling reaches its target after retirement"
        );
        assert_eq!(fresh.value(), 1.0, "reentrantly registered run ticks next");
        assert!(!registry.has_running(), "completed runs quiesce");
        if let RegistryRemoval::Child = removal {
            assert_eq!(
                *child_order.borrow(),
                vec!["before", "after first", "after second"]
            );
        }
        registry.unregister(&sibling_id);
        registry.unregister(&fresh_id);
        assert!(registry.is_empty());
        drop(sibling_children);
    }
}

#[test]
fn registry_unregister_retires_last_owner_outside_registry_guard() {
    registry_retirement_reentry(RegistryRemoval::Controller);
}

#[test]
#[expect(
    clippy::redundant_clone,
    reason = "owning registry and token clones must authorize the same removal"
)]
fn registry_tokens_only_remove_their_own_admission() {
    let a = AnimationRegistry::new();
    let b = AnimationRegistry::new();
    let first = AnimationController::builder(Duration::from_secs(1)).build();
    let second = AnimationController::builder(Duration::from_secs(1)).build();
    let a_id = a
        .try_register_resuming(&first, Duration::ZERO)
        .expect("first registry admission");
    let b_id = b
        .try_register_resuming(&second, Duration::ZERO)
        .expect("second registry admission");
    first.forward().expect("first run");
    second.forward().expect("second run");
    a.unregister(&b_id);
    b.unregister(&a_id);
    assert_eq!(
        a.len(),
        1,
        "foreign first-slot token preserves first registry"
    );
    assert_eq!(
        b.len(),
        1,
        "foreign first-slot token preserves second registry"
    );
    for registry in [&a, &b] {
        registry.tick_all(
            &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.0)),
        );
        registry.tick_all(
            &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.5)),
        );
    }
    assert_eq!(first.value(), 0.5);
    assert_eq!(second.value(), 0.5);
    a.clone().unregister(&a_id.clone());
    assert!(a.is_empty(), "owning registry clone accepts cloned token");
    let replacement_id = a
        .try_register_resuming(&first, Duration::ZERO)
        .expect("private token admission");
    a.unregister(&a_id);
    a.unregister(&b_id);
    assert_eq!(
        a.len(),
        1,
        "stale or foreign token cannot remove fresh admission"
    );
    a.tick_all(&flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.5)));
    a.tick_all(&flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.0)));
    assert_eq!(first.value(), 0.5, "fresh admission has its own anchor");
    a.tick_all(&flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.5)));
    assert_eq!(first.value(), 1.0);
    a.unregister(&replacement_id);
    b.unregister(&b_id);

    let expired = {
        let registry = AnimationRegistry::new();
        registry
            .try_register_resuming(
                &AnimationController::builder(Duration::from_secs(1)).build(),
                Duration::ZERO,
            )
            .expect("private token admission")
    };
    let unrelated = AnimationRegistry::new();
    let resident = AnimationController::builder(Duration::from_secs(1)).build();
    let resident_id = unrelated
        .try_register_resuming(&resident, Duration::ZERO)
        .expect("private token admission");
    unrelated.unregister(&expired);
    assert_eq!(
        unrelated.len(),
        1,
        "expired owner token cannot name a new registry"
    );
    unrelated.unregister(&resident_id);

    let parents = [AnimationRegistry::new(), AnimationRegistry::new()];
    let expired_child = {
        let parent = AnimationRegistry::new();
        parent
            .attach_child(&AnimationRegistry::new())
            .expect("temporary child admission")
    };
    let children = [AnimationRegistry::new(), AnimationRegistry::new()];
    let animations = [
        AnimationController::builder(Duration::from_secs(1)).build(),
        AnimationController::builder(Duration::from_secs(1)).build(),
    ];
    let child_ids: Vec<_> = parents
        .iter()
        .zip(&children)
        .zip(&animations)
        .map(|((parent, child), animation)| {
            child
                .try_register_resuming(animation, Duration::ZERO)
                .expect("private token admission");
            animation.forward().expect("nested run");
            parent.attach_child(child).expect("nested admission")
        })
        .collect();
    parents[0].detach_child(&child_ids[1]);
    parents[1].detach_child(&child_ids[0]);
    parents[0].detach_child(&expired_child);
    for parent in &parents {
        parent.tick_all(
            &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.0)),
        );
        parent.tick_all(
            &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.5)),
        );
    }
    assert_eq!(
        animations[0].value(),
        0.5,
        "foreign child token preserves first nested run"
    );
    assert_eq!(
        animations[1].value(),
        0.5,
        "foreign child token preserves second nested run"
    );
    let own_controller = AnimationController::builder(Duration::from_secs(1)).build();
    let controller_id = parents[0]
        .try_register_resuming(&own_controller, Duration::ZERO)
        .expect("private token admission");
    own_controller.forward().expect("parent run");
    parents[0].detach_child(&controller_id);
    parents[0].unregister(&child_ids[0]);
    parents[0].tick_all(
        &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.5)),
    );
    parents[0].tick_all(
        &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.0)),
    );
    assert_eq!(
        own_controller.value(),
        0.5,
        "child removal refuses controller token"
    );
    assert_eq!(
        animations[0].value(),
        1.0,
        "controller removal refuses child token"
    );
    parents[0].clone().detach_child(&child_ids[0].clone());
    parents[0].detach_child(&child_ids[0]);
    animations[0]
        .reverse()
        .expect("detached child starts a new run");
    parents[0].tick_all(
        &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.5)),
    );
    assert_eq!(
        animations[0].value(),
        1.0,
        "own child removal stopped nested ticks"
    );
    let reattached = parents[0]
        .attach_child(&children[0])
        .expect("fresh child admission");
    parents[0].detach_child(&child_ids[0]);
    parents[0].tick_all(
        &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.5)),
    );
    parents[0].tick_all(
        &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(2.0)),
    );
    assert_eq!(
        animations[0].value(),
        0.5,
        "stale child token preserves new admission"
    );
    parents[0].detach_child(&reattached);
    parents[0].unregister(&controller_id);
}

#[test]
fn registry_detach_retires_last_child_outside_parent_guard() {
    registry_retirement_reentry(RegistryRemoval::Child);
}

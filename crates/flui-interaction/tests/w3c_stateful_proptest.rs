//! Stateful W3C property-based tests exercising randomized operation sequences
//! against `GestureBinding`, `GestureArena`, `FocusManager`, and `MouseTracker`.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;

use rustc_hash::FxHashSet;

use flui_foundation::geometry::{Offset, Point};
use flui_interaction::binding::GestureBinding;
use flui_interaction::events::{
    ButtonChange, CancelReason, DeviceId, PointerButton, PointerButtons, PointerCancel,
    PointerEvent, PointerKind, PointerMove, PointerPress, PointerRelease, PointerSource,
};
use flui_interaction::focus::{FocusAttachment, FocusManager, FocusNode};
use flui_interaction::gesture::{
    GestureArena, GestureArenaEntry, GestureArenaMember, GestureContest, GestureDisposition,
};
use flui_interaction::ids::{FocusNodeId, InputSurface, PointerId, RegionId};
use flui_interaction::pointer::{
    HitTestEntry, HitTestResult, InteractionLane, MouseRegionCallbacks, MouseTracker,
    MouseTrackerAnnotation, PointerMotionKind, RenderId,
};
use flui_platform::EventTime;
use flui_platform::input::pointer::{PenTool, PointerPosition, PointerSample};
use proptest::prelude::*;

fn sample(ms: u64, x: f64, y: f64) -> PointerSample {
    PointerSample::new(
        EventTime::from_nanos(ms * 1_000_000),
        PointerPosition::try_new(Point::new(x, y)).expect("finite point"),
    )
}

fn pointer_source(idx: u8, kind_idx: u8) -> PointerSource {
    let id = PointerId::new(NonZeroU64::new(u64::from(idx) + 1).expect("nonzero"));
    let kind = match kind_idx % 4 {
        0 => PointerKind::Mouse,
        1 => PointerKind::Touch,
        2 => PointerKind::Pen { tool: PenTool::Tip },
        _ => PointerKind::Pen {
            tool: PenTool::Eraser,
        },
    };
    let device = DeviceId::try_from(u64::from(kind_idx % 4) + 1).expect("device");
    PointerSource::new(id, kind).with_device(device)
}

#[derive(Debug, Clone)]
enum BindingOp {
    Down {
        ptr: u8,
        kind: u8,
        secondary: bool,
        x: i16,
        y: i16,
    },
    Move {
        ptr: u8,
        kind: u8,
        x: i16,
        y: i16,
    },
    ChordPress {
        ptr: u8,
        kind: u8,
        x: i16,
        y: i16,
    },
    ChordRelease {
        ptr: u8,
        kind: u8,
        x: i16,
        y: i16,
    },
    Up {
        ptr: u8,
        kind: u8,
        secondary: bool,
        x: i16,
        y: i16,
    },
    Cancel {
        ptr: u8,
        kind: u8,
    },
    Hover {
        ptr: u8,
        kind: u8,
        x: i16,
        y: i16,
    },
    Flush,
    WindowLeft,
    CancelActive,
    Pause,
}

fn binding_op_strategy() -> impl Strategy<Value = BindingOp> {
    prop_oneof![
        (
            0_u8..3,
            0_u8..4,
            any::<bool>(),
            -200_i16..200,
            -200_i16..200
        )
            .prop_map(|(ptr, kind, secondary, x, y)| BindingOp::Down {
                ptr,
                kind,
                secondary,
                x,
                y,
            }),
        (0_u8..3, 0_u8..4, -200_i16..200, -200_i16..200)
            .prop_map(|(ptr, kind, x, y)| BindingOp::Move { ptr, kind, x, y }),
        (0_u8..3, 0_u8..4, -200_i16..200, -200_i16..200)
            .prop_map(|(ptr, kind, x, y)| BindingOp::ChordPress { ptr, kind, x, y }),
        (0_u8..3, 0_u8..4, -200_i16..200, -200_i16..200)
            .prop_map(|(ptr, kind, x, y)| BindingOp::ChordRelease { ptr, kind, x, y }),
        (
            0_u8..3,
            0_u8..4,
            any::<bool>(),
            -200_i16..200,
            -200_i16..200
        )
            .prop_map(|(ptr, kind, secondary, x, y)| BindingOp::Up {
                ptr,
                kind,
                secondary,
                x,
                y,
            }),
        (0_u8..3, 0_u8..4).prop_map(|(ptr, kind)| BindingOp::Cancel { ptr, kind }),
        (0_u8..3, 0_u8..4, -200_i16..200, -200_i16..200)
            .prop_map(|(ptr, kind, x, y)| BindingOp::Hover { ptr, kind, x, y }),
        Just(BindingOp::Flush),
        Just(BindingOp::WindowLeft),
        Just(BindingOp::CancelActive),
        Just(BindingOp::Pause),
    ]
}

#[derive(Debug, Clone)]
enum ArenaOp {
    Add { ptr: u8, member: u8 },
    Close { ptr: u8 },
    Resolve { ptr: u8, member: u8, accept: bool },
    Sweep { ptr: u8 },
    Abandon { ptr: u8 },
}

fn arena_op_strategy() -> impl Strategy<Value = ArenaOp> {
    prop_oneof![
        (0_u8..3, 0_u8..4).prop_map(|(ptr, member)| ArenaOp::Add { ptr, member }),
        (0_u8..3).prop_map(|ptr| ArenaOp::Close { ptr }),
        (0_u8..3, 0_u8..4, any::<bool>()).prop_map(|(ptr, member, accept)| ArenaOp::Resolve {
            ptr,
            member,
            accept
        }),
        (0_u8..3).prop_map(|ptr| ArenaOp::Sweep { ptr }),
        (0_u8..3).prop_map(|ptr| ArenaOp::Abandon { ptr }),
    ]
}

#[derive(Debug, Clone)]
enum FocusOp {
    Attach { child: usize, parent: usize },
    Detach { node: usize },
    Request { node: usize },
    Unfocus { node: usize },
    SetCanRequest { node: usize, allow: bool },
    SetSkip { node: usize, skip: bool },
    SetDescendantsFocusable { node: usize, allow: bool },
    Next,
    Prev,
}

fn focus_op_strategy() -> impl Strategy<Value = FocusOp> {
    prop_oneof![
        (1_usize..6, 0_usize..6).prop_map(|(child, parent)| FocusOp::Attach { child, parent }),
        (1_usize..6).prop_map(|node| FocusOp::Detach { node }),
        (1_usize..6).prop_map(|node| FocusOp::Request { node }),
        (1_usize..6).prop_map(|node| FocusOp::Unfocus { node }),
        (1_usize..6, any::<bool>())
            .prop_map(|(node, allow)| FocusOp::SetCanRequest { node, allow }),
        (1_usize..6, any::<bool>()).prop_map(|(node, skip)| FocusOp::SetSkip { node, skip }),
        (1_usize..6, any::<bool>())
            .prop_map(|(node, allow)| FocusOp::SetDescendantsFocusable { node, allow }),
        Just(FocusOp::Next),
        Just(FocusOp::Prev),
    ]
}

#[derive(Debug, Clone)]
enum HoverOp {
    Move {
        device: u8,
        mask: u8,
        x: i16,
        y: i16,
    },
    WindowLeft,
    RemoveDevice {
        device: u8,
    },
    Refresh {
        mask: u8,
    },
}

fn hover_op_strategy() -> impl Strategy<Value = HoverOp> {
    prop_oneof![
        (0_u8..2, 0_u8..16, 0_i16..100, 0_i16..100)
            .prop_map(|(device, mask, x, y)| HoverOp::Move { device, mask, x, y }),
        Just(HoverOp::WindowLeft),
        (0_u8..2).prop_map(|device| HoverOp::RemoveDevice { device }),
        (0_u8..16).prop_map(|mask| HoverOp::Refresh { mask }),
    ]
}

struct RecordingMember {
    accepted: Rc<Cell<u32>>,
    rejected: Rc<Cell<u32>>,
}

impl GestureArenaMember for RecordingMember {
    fn accept_gesture(&self, _contest: GestureContest) {
        self.accepted.set(self.accepted.get() + 1);
    }

    fn reject_gesture(&self, _contest: GestureContest) {
        self.rejected.set(self.rejected.get() + 1);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn gesture_binding_w3c_pointer_state_machine_invariants(
        ops in proptest::collection::vec(binding_op_strategy(), 1..48),
    ) {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::new();

        let target = lane.enter(|| {
            handle.register_pointer(|_| {}).expect("pointer target")
        });

        let mut time_ms = 1_u64;
        let mut active_buttons = [PointerButtons::NONE; 3];

        lane.enter(|| -> Result<(), TestCaseError> {
            for op in ops {
                time_ms += 2;
                let make_hit = || {
                    let mut hit = HitTestResult::new();
                    hit.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target.clone()));
                    hit
                };
                match op {
                    BindingOp::Down { ptr, kind, secondary, x, y } => {
                        let source = pointer_source(ptr, kind);
                        let btn = if secondary {
                            PointerButton::SECONDARY
                        } else {
                            PointerButton::PRIMARY
                        };
                        let buttons = PointerButtons::only(btn);
                        active_buttons[usize::from(ptr)] = buttons;
                        let event = PointerEvent::Down(PointerPress::new(
                            source,
                            btn,
                            buttons,
                            sample(time_ms, f64::from(x), f64::from(y)),
                        ));
                        binding.handle_pointer_event(&event, |_| make_hit());
                    }
                    BindingOp::Move { ptr, kind, x, y } => {
                        let source = pointer_source(ptr, kind);
                        let buttons = active_buttons[usize::from(ptr)];
                        let event = PointerEvent::Move(PointerMove::new(
                            source,
                            buttons,
                            sample(time_ms, f64::from(x), f64::from(y)),
                        ));
                        binding.handle_pointer_event(&event, |_| make_hit());
                    }
                    BindingOp::ChordPress { ptr, kind, x, y } => {
                        let source = pointer_source(ptr, kind);
                        let buttons = active_buttons[usize::from(ptr)].with(PointerButton::SECONDARY);
                        active_buttons[usize::from(ptr)] = buttons;
                        let event = PointerEvent::ButtonChange(ButtonChange::Pressed(
                            PointerPress::new(
                                source,
                                PointerButton::SECONDARY,
                                buttons,
                                sample(time_ms, f64::from(x), f64::from(y)),
                            ),
                        ));
                        binding.handle_pointer_event(&event, |_| make_hit());
                    }
                    BindingOp::ChordRelease { ptr, kind, x, y } => {
                        let source = pointer_source(ptr, kind);
                        let buttons = active_buttons[usize::from(ptr)].without(PointerButton::SECONDARY);
                        active_buttons[usize::from(ptr)] = buttons;
                        let event = PointerEvent::ButtonChange(ButtonChange::Released(
                            PointerRelease::new(
                                source,
                                PointerButton::SECONDARY,
                                buttons,
                                sample(time_ms, f64::from(x), f64::from(y)),
                            ),
                        ));
                        binding.handle_pointer_event(&event, |_| make_hit());
                    }
                    BindingOp::Up { ptr, kind, secondary, x, y } => {
                        let source = pointer_source(ptr, kind);
                        let btn = if secondary {
                            PointerButton::SECONDARY
                        } else {
                            PointerButton::PRIMARY
                        };
                        active_buttons[usize::from(ptr)] = PointerButtons::NONE;
                        let event = PointerEvent::Up(PointerRelease::new(
                            source,
                            btn,
                            PointerButtons::NONE,
                            sample(time_ms, f64::from(x), f64::from(y)),
                        ));
                        binding.handle_pointer_event(&event, |_| make_hit());
                    }
                    BindingOp::Cancel { ptr, kind } => {
                        let source = pointer_source(ptr, kind);
                        active_buttons[usize::from(ptr)] = PointerButtons::NONE;
                        let event = PointerEvent::Cancel(PointerCancel::new(
                            source,
                            EventTime::from_nanos(time_ms * 1_000_000),
                            CancelReason::Platform,
                        ));
                        binding.handle_pointer_event(&event, |_| make_hit());
                    }
                    BindingOp::Hover { ptr, kind, x, y } => {
                        let source = pointer_source(ptr, kind);
                        let event = PointerEvent::Move(PointerMove::new(
                            source,
                            PointerButtons::NONE,
                            sample(time_ms, f64::from(x), f64::from(y)),
                        ));
                        binding.handle_pointer_event(&event, |_| make_hit());
                    }
                    BindingOp::Flush => {
                        binding.flush_pending_moves();
                        prop_assert!(!binding.has_pending_motion());
                        prop_assert_eq!(binding.pending_move_count(), 0);
                    }
                    BindingOp::WindowLeft => {
                        binding.mouse_tracker().dispatch_window_left();
                    }
                    BindingOp::CancelActive => {
                        active_buttons = [PointerButtons::NONE; 3];
                        binding.cancel_active_pointers();
                    }
                    BindingOp::Pause => {
                        active_buttons = [PointerButtons::NONE; 3];
                        binding.handle_lifecycle_pause();
                        prop_assert!(!binding.has_pending_motion());
                        prop_assert_eq!(binding.pending_move_count(), 0);
                    }
                }
                // O(1) pending_move_count and has_pending_motion must always agree.
                prop_assert_eq!(
                    binding.has_pending_motion(),
                    binding.pending_move_count() > 0
                );
            }
            Ok(())
        })?;
    }

    #[test]
    fn gesture_arena_multi_pointer_random_contest_invariants(
        ops in proptest::collection::vec(arena_op_strategy(), 1..48),
    ) {
        let arena = GestureArena::new();
        let ptr_id = |p: u8| PointerId::new(NonZeroU64::new(u64::from(p) + 1).expect("nonzero"));

        type MemberCounts = (Rc<Cell<u32>>, Rc<Cell<u32>>);
        let mut members: [[Option<Rc<RecordingMember>>; 4]; 3] = Default::default();
        let mut records: [[Option<MemberCounts>; 4]; 3] = Default::default();
        let mut entries: [[Option<GestureArenaEntry>; 4]; 3] = Default::default();

        let check_contest = |pointer_records: &[Option<MemberCounts>; 4]| -> Result<(), TestCaseError> {
            let mut winners = 0_u32;
            for rec in pointer_records.iter().flatten() {
                let (accepted, rejected) = (rec.0.get(), rec.1.get());
                prop_assert!(
                    accepted + rejected <= 1,
                    "arena member received multiple verdicts: accepted={}, rejected={}",
                    accepted,
                    rejected
                );
                winners += accepted;
            }
            prop_assert!(
                winners <= 1,
                "at most one winner may accept a pointer contest, got {}",
                winners
            );
            Ok(())
        };

        for op in ops {
            match op {
                ArenaOp::Add { ptr, member } => {
                    let p = usize::from(ptr);
                    let m = usize::from(member);
                    let pointer = ptr_id(ptr);
                    let contest_settled = records[p]
                        .iter()
                        .flatten()
                        .any(|(acc, _)| acc.get() > 0)
                        || (records[p].iter().any(Option::is_some)
                            && records[p]
                                .iter()
                                .flatten()
                                .all(|(acc, rej)| acc.get() + rej.get() > 0));
                    if contest_settled {
                        check_contest(&records[p])?;
                        members[p] = Default::default();
                        records[p] = Default::default();
                        entries[p] = Default::default();
                    }
                    if entries[p][m].is_none() {
                        let accepted = Rc::new(Cell::new(0));
                        let rejected = Rc::new(Cell::new(0));
                        let member_obj = Rc::new(RecordingMember {
                            accepted: Rc::clone(&accepted),
                            rejected: Rc::clone(&rejected),
                        });
                        let entry = arena.add(pointer, &member_obj);
                        members[p][m] = Some(member_obj);
                        records[p][m] = Some((accepted, rejected));
                        entries[p][m] = Some(entry);
                    }
                }
                ArenaOp::Close { ptr } => {
                    arena.close(ptr_id(ptr));
                }
                ArenaOp::Resolve { ptr, member, accept } => {
                    let p = usize::from(ptr);
                    let m = usize::from(member);
                    if let Some(entry) = entries[p][m].as_ref() {
                        let disposition = if accept {
                            GestureDisposition::Accepted
                        } else {
                            GestureDisposition::Rejected
                        };
                        entry.resolve(disposition);
                    }
                }
                ArenaOp::Sweep { ptr } => {
                    let p = usize::from(ptr);
                    arena.sweep(ptr_id(ptr));
                    check_contest(&records[p])?;
                    members[p] = Default::default();
                    records[p] = Default::default();
                    entries[p] = Default::default();
                }
                ArenaOp::Abandon { ptr } => {
                    let p = usize::from(ptr);
                    arena.abandon(ptr_id(ptr));
                    check_contest(&records[p])?;
                    members[p] = Default::default();
                    records[p] = Default::default();
                    entries[p] = Default::default();
                }
            }
        }

        // Settle every remaining pointer contest cleanly.
        for (p, pointer_records) in records.iter().enumerate() {
            let ptr = ptr_id(u8::try_from(p).expect("fits u8"));
            arena.close(ptr);
            arena.sweep(ptr);
            check_contest(pointer_records)?;
        }
    }

    #[test]
    fn focus_manager_random_tree_and_focus_invariants(
        ops in proptest::collection::vec(focus_op_strategy(), 1..48),
    ) {
        let manager = FocusManager::new();
        let root = manager.root_scope();
        let nodes: Vec<Rc<FocusNode>> = (0..5)
            .map(|i| FocusNode::with_debug_label(format!("n{i}")))
            .collect();

        // Track parent indices and attachment guards to avoid cycles when attaching.
        let mut parent_of: [Option<usize>; 6] = [None; 6];
        let mut attachments: [Option<FocusAttachment>; 6] = Default::default();
        let is_ancestor =
            |parent_of: &[Option<usize>; 6], ancestor: usize, mut cur: usize| -> bool {
                while let Some(p) = parent_of[cur] {
                    if p == ancestor {
                        return true;
                    }
                    cur = p;
                }
                false
            };

        for op in ops {
            match op {
                FocusOp::Attach { child, parent } => {
                    if child != parent && !is_ancestor(&parent_of, child, parent) {
                        let detached = match attachments[child].take() {
                            Some(old) => {
                                if old.detach() == flui_interaction::focus::FocusDetachOutcome::Detached {
                                    manager.settle_orphaned_focus();
                                    parent_of[child] = None;
                                    true
                                } else {
                                    attachments[child] = Some(old);
                                    false
                                }
                            }
                            None => true,
                        };
                        if detached {
                            let att = if parent == 0 {
                                root.attach_node(&nodes[child - 1]).ok()
                            } else {
                                nodes[parent - 1].attach_node(&nodes[child - 1]).ok()
                            };
                            if let Some(att) = att {
                                attachments[child] = Some(att);
                                parent_of[child] = Some(parent);
                            }
                        }
                    }
                }
                FocusOp::Detach { node } => {
                    if let Some(old) = attachments[node].take() {
                        if old.detach() == flui_interaction::focus::FocusDetachOutcome::Detached {
                            manager.settle_orphaned_focus();
                            parent_of[node] = None;
                        } else {
                            attachments[node] = Some(old);
                        }
                    }
                }
                FocusOp::Request { node } => {
                    let _ = nodes[node - 1].request_focus();
                }
                FocusOp::Unfocus { node } => {
                    nodes[node - 1].unfocus();
                }
                FocusOp::SetCanRequest { node, allow } => {
                    nodes[node - 1].set_can_request_focus(allow);
                }
                FocusOp::SetSkip { node, skip } => {
                    nodes[node - 1].set_skip_traversal(skip);
                }
                FocusOp::SetDescendantsFocusable { node, allow } => {
                    nodes[node - 1].set_descendants_are_focusable(allow);
                }
                FocusOp::Next => {
                    let _ = manager.focus_next();
                }
                FocusOp::Prev => {
                    let _ = manager.focus_previous();
                }
            }

            // Invariant 1: at most one primary focus across all nodes.
            let primary = manager.primary_focus();
            let mut primary_count = 0_usize;
            let mut primary_idx = None;
            for (i, n) in nodes.iter().enumerate() {
                let idx = i + 1;
                if n.has_primary_focus() {
                    primary_count += 1;
                    primary_idx = Some(idx);
                    prop_assert_eq!(primary.as_ref().map(|p| p.id()), Some(n.id()));
                    // Detached non-root node must never hold primary focus.
                    prop_assert!(parent_of[idx].is_some());
                    prop_assert!(n.can_request_focus());
                }
            }
            prop_assert!(primary_count <= 1);
            if primary.as_ref().is_some_and(|p| p.id() != root.id()) {
                prop_assert_eq!(primary_count, 1);
            }

            // Invariant 2: has_focus() holds iff node is primary or an ancestor of primary.
            let mut expected_focused: FxHashSet<FocusNodeId> = FxHashSet::default();
            if let Some(mut cur) = primary_idx {
                expected_focused.insert(nodes[cur - 1].id());
                while let Some(p) = parent_of[cur] {
                    if p > 0 {
                        expected_focused.insert(nodes[p - 1].id());
                    }
                    cur = p;
                }
            }
            for (i, n) in nodes.iter().enumerate() {
                prop_assert_eq!(
                    n.has_focus(),
                    expected_focused.contains(&n.id()),
                    "node {} has_focus() mismatch",
                    i + 1
                );
            }
        }
    }

    #[test]
    fn mouse_tracker_random_multi_device_hover_invariants(
        ops in proptest::collection::vec(hover_op_strategy(), 1..48),
    ) {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = MouseTracker::new();

        // Balance per (device_id, region_index): +1 on enter, -1 on exit.
        let balance: Rc<RefCell<[[i32; 4]; 2]>> = Rc::new(RefCell::new([[0; 4]; 2]));
        let targets: Vec<_> = lane.enter(|| {
            (0..4_usize)
                .map(|region_idx| {
                    let b_enter = Rc::clone(&balance);
                    let b_exit = Rc::clone(&balance);
                    handle
                        .register_mouse_region(MouseRegionCallbacks {
                            on_enter: Some(Rc::new(move |src, _| {
                                let dev = src.device.map_or(0, |d| (d.get().get() - 1) as usize);
                                let mut b = b_enter.borrow_mut();
                                b[dev][region_idx] += 1;
                                assert_eq!(
                                    b[dev][region_idx], 1,
                                    "double enter without exit on dev={dev}, region={region_idx}"
                                );
                            })),
                            on_exit: Some(Rc::new(move |src, _| {
                                let dev = src.device.map_or(0, |d| (d.get().get() - 1) as usize);
                                let mut b = b_exit.borrow_mut();
                                b[dev][region_idx] -= 1;
                                assert_eq!(
                                    b[dev][region_idx], 0,
                                    "exit without enter on dev={dev}, region={region_idx}"
                                );
                            })),
                            on_hover: None,
                        })
                        .expect("mouse region")
                })
                .collect()
        });

        let hit_for_mask = |mask: u8| -> HitTestResult {
            let mut hit = HitTestResult::new();
            for (idx, target) in targets.iter().enumerate() {
                if (mask & (1 << idx)) != 0 {
                    let id = RenderId::new(idx + 1);
                    hit.add(HitTestEntry::new(id).mouse_annotation(
                        MouseTrackerAnnotation::new(RegionId::new(idx + 1), target.clone()),
                    ));
                }
            }
            hit
        };

        let mut time_ms = 1_u64;
        lane.enter(|| -> Result<(), TestCaseError> {
            for op in ops {
                time_ms += 2;
                match op {
                    HoverOp::Move { device, mask, x, y } => {
                        let ptr = PointerId::new(
                            NonZeroU64::new(u64::from(device) + 1).expect("nonzero"),
                        );
                        let dev = DeviceId::try_from(u64::from(device) + 1).expect("device");
                        let source = PointerSource::new(ptr, PointerKind::Mouse).with_device(dev);
                        let event = PointerEvent::Move(PointerMove::new(
                            source,
                            PointerButtons::NONE,
                            sample(time_ms, f64::from(x), f64::from(y)),
                        ));
                        let hit = hit_for_mask(mask);
                        tracker.update_with_motion(&event, PointerMotionKind::Hover, &hit);
                    }
                    HoverOp::WindowLeft => {
                        tracker.dispatch_window_left();
                        for dev_idx in 0..2_u64 {
                            let dev = DeviceId::try_from(dev_idx + 1).expect("device");
                            prop_assert!(tracker.device_active_regions(dev).is_empty());
                            prop_assert_eq!(balance.borrow()[dev_idx as usize], [0; 4]);
                        }
                    }
                    HoverOp::RemoveDevice { device } => {
                        let dev = DeviceId::try_from(u64::from(device) + 1).expect("device");
                        tracker.remove_device(dev);
                        prop_assert!(tracker.device_active_regions(dev).is_empty());
                        prop_assert_eq!(balance.borrow()[usize::from(device)], [0; 4]);
                    }
                    HoverOp::Refresh { mask } => {
                        tracker.refresh_devices(None, |surface: InputSurface, _: Offset<f64>, _| {
                            if surface == InputSurface::Window {
                                hit_for_mask(mask)
                            } else {
                                HitTestResult::new()
                            }
                        });
                    }
                }
            }
            Ok(())
        })?;
    }
}

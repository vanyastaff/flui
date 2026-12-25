//! What the host reads of the services that keep an application within reach, and the
//! right to come forward that a choice carries (ADR-0534 §9, §12).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use flui_platform::capability::{ForwardToken, WayBack};
use web_time::Instant;

/// A way back that never opened counts as lost: an application started hidden waits
/// for its panel no longer than for one that went.
#[test]
fn an_application_is_out_of_reach_while_no_way_back_it_offered_is_open() {
    let way_back = WayBack::default();
    assert!(!way_back.is_lost(), "it never had one");
    let (first, second) = (way_back.reachable(), way_back.reachable());
    assert!(way_back.is_lost(), "neither is there yet");
    first.set(true);
    first.set(true);
    second.set(true);
    first.set(false);
    assert!(!way_back.is_lost(), "the second is");
    drop(second);
    assert!(way_back.is_lost());
    drop(first);
    assert!(way_back.is_lost(), "a closed one is not closed twice");
}

#[test]
fn the_host_hears_of_each_change_and_forgets_what_a_run_before_offered() {
    let way_back = WayBack::default();
    let left_over = way_back.reachable();
    let heard = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&heard);
    way_back.watch(move || {
        counted.fetch_add(1, Ordering::Relaxed);
    });
    assert!(!way_back.was_offered());
    left_over.set(true);
    left_over.set(true);
    assert_eq!(heard.load(Ordering::Relaxed), 1, "it opened once");
    drop(left_over);
    assert_eq!(heard.load(Ordering::Relaxed), 2);
}

#[test]
fn the_right_to_come_forward_is_spent_once_and_ends() {
    let way_back = WayBack::default();
    let now = Instant::now();
    let later = now + Duration::from_secs(10);
    let token = |name: &str| ForwardToken::Activation(name.to_owned());
    way_back.may_come_forward(token("first"), later);
    way_back.may_come_forward(token("second"), later);
    assert_eq!(way_back.take_forward(now), Some(token("second")));
    assert_eq!(way_back.take_forward(now), None);
    way_back.may_come_forward(token("late"), later);
    assert_eq!(way_back.take_forward(later), None, "ten seconds are over");
}

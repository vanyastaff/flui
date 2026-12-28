//! `CurvedAnimation` over a running parent.

use std::time::Duration;

use flui_animation::{Animation, AnimationController, Cubic, Curve, CurvedAnimation, curves};

#[test]
fn reverse_curve_locked_to_run_entry_direction() {
    // A run that entered Forward keeps
    // the forward curve even if the parent's status flips to Reverse
    // mid-run; the reverse curve only applies to a run entered in
    // Reverse. Without the lock, a mid-run `reverse()` would swap curves
    // underneath the value and cause a visual jump.
    let controller =
        std::rc::Rc::new(AnimationController::builder(Duration::from_millis(100)).build());
    // Forward curve is the identity cubic; the reverse curve is strongly
    // sub-linear at t=0.5, so any curve swap is observable there.
    let curved = CurvedAnimation::new(
        controller.clone() as std::rc::Rc<dyn Animation<f64>>,
        Cubic::new(0.0, 0.0, 1.0, 1.0), // y(x) = x
    )
    .reverse_curve(curves::EASE_IN_QUINT);

    controller.set_value(0.5).expect("no build is running");
    let _ = controller.forward();
    let during_forward = curved.value();

    // Flip direction mid-run: the captured Forward direction must keep
    // the (≈linear) forward curve active.
    let _ = controller.reverse();
    let during_flip = curved.value();
    assert!(
        (during_forward - during_flip).abs() < 1e-3,
        "mid-run direction flip must not swap curves (forward {during_forward} vs flipped {during_flip})"
    );

    // Settle the run, then start a fresh run in Reverse: now the reverse
    // curve applies from the start.
    controller.set_value(1.0).expect("no build is running"); // ForwardSettled -> direction lock cleared
    let _ = controller.reverse();
    controller.set_value(0.5).expect("no build is running");
    let reverse_run = curved.value();
    let expected = curves::EASE_IN_QUINT.transform(0.5);
    assert!(
        (reverse_run - expected).abs() < 1e-3,
        "a run entered in Reverse must use the reverse curve ({reverse_run} vs {expected})"
    );

    drop(controller);
}

/// A run that comes to rest between the bounds, stopped there or sent there, leaves the parent's
/// value where it is, and so the curved one. The next run picks its own curve.
#[test]
fn a_reverse_run_resting_between_the_bounds_keeps_its_curve() {
    let ms = Duration::from_millis;
    type Rest = fn(&AnimationController);
    let rests: [(&str, Rest); 2] = [
        ("stopped", |controller| {
            controller.reverse().expect("a run");
            controller.tick_at(Duration::from_millis(50));
            controller.stop().expect("no build is running");
        }),
        ("sent halfway back", |controller| {
            controller.animate_back(0.5, None).expect("a run");
            controller.tick_at(Duration::from_millis(1000));
        }),
    ];
    for (case, rest) in rests {
        let controller = std::rc::Rc::new(AnimationController::builder(ms(100)).build());
        let curved = CurvedAnimation::new(
            controller.clone() as std::rc::Rc<dyn Animation<f64>>,
            Cubic::new(0.0, 0.0, 1.0, 1.0),
        )
        .reverse_curve(curves::EASE_IN_QUINT);
        controller.set_value(1.0).expect("no build is running");
        rest(&controller);

        assert!((controller.value() - 0.5).abs() < 1e-9, "{case}");
        assert!(!controller.is_animating(), "{case}");
        let expected = curves::EASE_IN_QUINT.transform(0.5);
        let resting = curved.value();
        assert!(
            (resting - expected).abs() < 1e-3,
            "{case}: rests at {resting}, on the reverse curve {expected}"
        );

        let _ = controller.forward();
        let forward = curved.value();
        assert!(
            (forward - 0.5).abs() < 1e-3,
            "{case}: a forward run takes the forward curve, not {forward}"
        );
    }
}

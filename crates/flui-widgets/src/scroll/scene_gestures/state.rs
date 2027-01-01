//! [`SceneGesturesState`]: the element state of a mounted scene, its build and
//! its event handlers, and the zoom keys.

use std::rc::Rc;

use flui_animation::{AnimationRegistry, DrivenController};
use flui_foundation::geometry::{Axis, Offset, Vec2};
use flui_foundation::panic::FirstPanic;
use flui_interaction::focus::{FocusNode, FocusNodeRegistration};
use flui_interaction::gesture::{GestureEndReason, PointerGestures, Velocity};
use flui_interaction::gesture::{
    ScaleEndDetails, ScaleStartDetails, ScaleStartMode, ScaleUpdateDetails,
};
use flui_interaction::pointer::EventPropagation;
use flui_interaction::pointer::HitTestBehavior;
use flui_interaction::{events::PointerEvent, pointer::WheelPreferencesProvider};
use flui_objects::StackFit;
use flui_platform::TargetPlatform;
use flui_platform::input::pointer::TouchpadHoldPhase;
use flui_platform::{
    input::keyboard::Modifiers,
    input::pointer::{PanZoomEvent, PanZoomPhase, ScrollEvent},
};
use flui_rendering::pipeline::PipelineCell;
use flui_view::prelude::*;
use flui_view::{BoxedView, IntoView, ViewExt, ViewState};

use super::alternatives::{AlternativesMount, PanAction, ZoomAction};
use super::input::{PanAxis, WheelScaleGate, ZoomIntent};
use super::mounted::{MountedScene, align_to_axis, dominant_axis};
use super::reveal::SceneReveal;
use super::rules::{SceneRules, SceneStep};
use super::run::Motion;
use super::semantics::scene_semantics;
use super::zoom::{double_tap, wheel_zoom};
use super::{SceneEvent, SceneGestures};
use crate::anchored_box::AnchoredBox;
use crate::interaction::focus_reveal::{FocusRevealScope, SharedRevealTarget};
use crate::scroll::nested::{NestedScrollScope, ScrollDevice, ScrollEndReason};
use crate::{
    Actions, AnimatedBuilder, Focus, GestureDetector, Listener, Positioned, Shortcuts,
    SingleActivator, Stack, TransformSlot,
};
use flui_view::environment::{AnimationRegistryScope, GestureArenaScope};

/// Persistent state for [`SceneGestures`].
pub struct SceneGesturesState<R: SceneRules> {
    pub(super) core: Rc<MountedScene<R>>,
    /// The node the arrow keys reach this scene through, from a focused row
    /// inside it.
    pub(super) keys: Rc<FocusNode>,
    /// Ends the keyboard sequence a held arrow began when the key is
    /// cancelled instead of released here.
    pub(super) _key_cancel: FocusNodeRegistration,
    pub(super) writer: WriterSource,
    pub(super) controller: DrivenController,
    /// Identity only: the driven controller owns the registry seat.
    pub(super) clock: Option<AnimationRegistry>,
    pub(super) wheel_preferences: Option<WheelPreferencesProvider>,
    /// Brings what takes the focus in the scene into the view of it.
    pub(super) reveal: Rc<SceneReveal<R>>,
}

impl<R: SceneRules> std::fmt::Debug for SceneGesturesState<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneGesturesState")
            .field("rules", &self.core.rules)
            .field("input", &self.core.input.get())
            .finish_non_exhaustive()
    }
}

impl<R: SceneRules> ViewState<SceneGestures<R>> for SceneGesturesState<R> {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.core.pipeline.borrow_mut() = ctx.pipeline_owner();
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let incoming = ctx.pipeline_owner();
        let unchanged = match (&*self.core.pipeline.borrow(), &incoming) {
            (None, None) => true,
            (Some(current), Some(incoming)) => current.ptr_eq(incoming),
            _ => false,
        };
        if !unchanged {
            self.core.run.stop(ScrollEndReason::Cancelled);
        }
        *self.core.pipeline.borrow_mut() = incoming;
        drop(self.core.post_frame.replace(ctx.post_frame_handle()));
        self.writer = ctx.writer_source();
        let leaf = &self.core.leaf;
        *leaf.parent.borrow_mut() = NestedScrollScope::parent_of(ctx);
        leaf.plane.set_pipeline(
            self.core
                .pipeline
                .borrow()
                .as_ref()
                .map(PipelineCell::downgrade),
        );
        leaf.sequences.bind(GestureArenaScope::of(ctx));
        *leaf.settings.borrow_mut() = GestureArenaScope::settings_or_default_of(ctx);
        self.wheel_preferences = Some(GestureArenaScope::wheel_preferences_of(ctx));
        self.bind_animation_registry(ctx);
    }

    fn did_update_view(&mut self, old: &SceneGestures<R>, view: &SceneGestures<R>) {
        let core = &self.core;
        core.input.set(view.input);
        let outgoing = (
            core.rules.replace(view.rules.clone()),
            core.on_event.replace(view.on_event.clone()),
            core.controller.replace(view.controller.clone()),
        );
        drop(outgoing);
        let same_place = old.controller.ptr_eq(&view.controller);
        if !same_place {
            core.follow(&view.controller);
            if let Some(hold) = core.hold.take() {
                // The gesture goes on with the scene of the new controller.
                core.take_hold();
                drop(hold);
            }
        }
        let changed = old.rules != view.rules || !old.input.moves_as(&view.input);
        let run = core.run.run.borrow().clone();
        let goes_on = same_place && run.is_some_and(|run| run.outlives_its_rules());
        if !same_place || (changed && !goes_on) {
            core.run.stop(ScrollEndReason::Cancelled);
        }
    }

    fn dispose(&mut self) {
        self.core.run.close();
        self.core.readings.close();
        drop(self.core.hold.take());
        self.core.leaf.retire();
        self.controller.dispose();
    }

    fn build(&self, view: &SceneGestures<R>, ctx: &dyn BuildContext) -> impl IntoView {
        drop(self.reveal.parent.replace(FocusRevealScope::of(ctx)));
        let core = Rc::clone(&self.core);
        let mount = AlternativesMount {
            alternatives: view.alternatives.clone(),
            core: Rc::clone(&core),
            content: self.content(view),
        };
        let key_core = Rc::clone(&core);
        let keys = Focus::new(mount)
            .focus_node(Rc::clone(&self.keys))
            .can_request_focus(false)
            .on_key_event(move |_ctx, event| key_core.key_pan(event));
        let mut shortcuts = Shortcuts::new(keys);
        for (activator, intent) in zoom_keys(flui_view::environment::PlatformConvention::of(ctx)) {
            shortcuts = shortcuts.shortcut(activator, intent);
        }
        let actions = Actions::new(shortcuts)
            .action(ZoomAction(Rc::clone(&core)))
            .action(PanAction(Rc::clone(&core)))
            .boxed();
        // Place the scene's numeric zoom semantics above `Focus` so an
        // enclosing `Semantics::label(...)` merges onto the scene's own node
        // even when child content pans out of the view.
        let messages = crate::Messages::of(ctx);
        AnimatedBuilder::new(core.readings.listenable(), move || {
            let reading = core.reading();
            core.readings.built_with(reading);
            scene_semantics(&core, reading, &messages).child(actions.clone())
        })
    }
}

/// The keys that zoom a focused scene on `platform`: `+` (or `=`, its
/// unshifted key) and `-`, alone or with the platform's command key. The
/// collision table checks them on every platform.
pub(crate) fn zoom_keys(platform: TargetPlatform) -> Vec<(SingleActivator, ZoomIntent)> {
    let apple = matches!(platform, TargetPlatform::MacOS | TargetPlatform::iOS);
    let command = |activator: SingleActivator| {
        if apple {
            activator.meta()
        } else {
            activator.control()
        }
    };
    let mut keys = Vec::new();
    for (character, intent) in [
        ("+", ZoomIntent::In),
        ("=", ZoomIntent::In),
        ("-", ZoomIntent::Out),
    ] {
        keys.push((SingleActivator::character_ignoring_shift(character), intent));
        keys.push((
            command(SingleActivator::character_ignoring_shift(character)),
            intent,
        ));
    }
    keys
}

impl<R: SceneRules> SceneGesturesState<R> {
    /// The recognized scene, wired once for a configuration: a gesture builds none of it again.
    #[expect(
        clippy::too_many_lines,
        reason = "one gesture-wiring closure set; splitting it fragments the capture set"
    )]
    pub(super) fn content(&self, view: &SceneGestures<R>) -> BoxedView {
        let core = Rc::clone(&self.core);
        let input = view.input;

        // -- Contacts and the native pinch (one transform slot) --------
        let start_core = Rc::clone(&core);
        let on_start = move |ctx: &mut EventContext<'_>, details: ScaleStartDetails| {
            let core = &start_core;
            // A gesture that catches a snap-back continues from where the
            // scene shows.
            core.controller().hand_over(|| {
                core.preempt();
                core.catch_stretch();
                // The gesture holds the scene until its end or cancel.
                core.take_hold();
            });
            core.gesture.reset();
            core.gesture
                .pan_start_local
                .set(Some(details.local_focal_point));
            let native = details.pointer_count == 0;
            core.gesture.native.set(native);
            if !native {
                core.leaf.begin_contact();
                // A contact gives the scene the keys, as a drag gives a
                // scrollable its own.
                let row = core.row_focus.borrow().clone();
                if let Some(row) = row {
                    let _ = row.request_focus();
                }
            }
            if let Some(on_event) = core.on_event() {
                on_event(
                    ctx,
                    SceneEvent::Started {
                        focal_point: details.focal_point,
                        local_focal_point: details.local_focal_point,
                    },
                );
            }
        };

        let update_core = Rc::clone(&core);
        let on_update = move |ctx: &mut EventContext<'_>, details: ScaleUpdateDetails| {
            let core = &update_core;
            // Sent somewhere since the last step: the fingers have it.
            core.controller().retire();
            let input = core.input.get();
            let from = core.controller().place();
            let gesture = &core.gesture;
            // In logarithms: the ratio of two extreme cumulative factors overflows.
            let log_scale = details.scale.ln() - gesture.scale.replace(details.scale).ln();
            let turn = details.rotation - gesture.rotation.replace(details.rotation);
            let delta = details.focal_point_delta;
            if input.pan_axis == PanAxis::Aligned
                && gesture.current_axis.get().is_none()
                && let Some(start_local) = gesture.pan_start_local.get()
            {
                let total = details.local_focal_point - start_local;
                if total != Offset::ZERO {
                    gesture.current_axis.set(Some(dominant_axis(total)));
                }
            }
            let locked = core.lock(delta);
            // Scale and turn about the focal point where it was; the
            // focal motion follows as a pan.
            let log_scale = if input.scale_enabled && log_scale.is_finite() {
                log_scale
            } else {
                0.0
            };
            let turn = if input.rotation_enabled { turn } else { 0.0 };
            if log_scale != 0.0 || turn != 0.0 {
                core.pinch(details.local_focal_point - delta, log_scale, turn);
            }
            if gesture.native.get() {
                if input.pan_enabled {
                    let _ = core.translate(locked, true);
                }
            } else if delta != Offset::ZERO {
                let _ = core.leaf.contact_step(
                    Vec2::new(-delta.dx, -delta.dy),
                    details.local_focal_point,
                    |offer| core.consume(offer, core.leaf.contact_holds()),
                );
            }
            if let Some(on_event) = core.on_event() {
                on_event(
                    ctx,
                    SceneEvent::Updated {
                        focal_point: details.focal_point,
                        local_focal_point: details.local_focal_point,
                        pan: if input.pan_enabled {
                            locked
                        } else {
                            Offset::ZERO
                        },
                        from,
                        to: core.controller().place(),
                    },
                );
            }
        };

        let end_core = Rc::clone(&core);
        let on_end = move |ctx: &mut EventContext<'_>, details: ScaleEndDetails| {
            let core = &end_core;
            // Let go below, once a run has the scene, so that nobody hears of a rest between them.
            let hold = core.hold.take();
            let input = core.input.get();
            let velocity = core.lock(details.focal_fling_velocity().pixels_per_second);
            core.gesture.reset();
            let native = core.gesture.native.replace(false);
            let stretch = core.stretch();
            // A participant that fails at the release still leaves the
            // sequence to the run below, which owns its end; the failure
            // resumes after it.
            let mut failure = FirstPanic::new();
            let sequence = if native {
                None
            } else {
                core.leaf
                    .release(Vec2::new(-velocity.dx, -velocity.dy), &mut failure)
            };
            failure.contain(|| {
                if !stretch.is_rest() {
                    // Pulled past the bounds: the scene comes back, and no
                    // inertia runs from outside them.
                    core.run.snap_back(
                        core,
                        Motion::Release(stretch),
                        sequence.map(|(sequence, _)| sequence),
                    );
                } else if native {
                    if input.pan_enabled {
                        core.run.start(core, velocity, None);
                    }
                } else if let Some((sequence, held)) = sequence {
                    let own = Offset::new(
                        if held[0] { velocity.dx } else { 0.0 },
                        if held[1] { velocity.dy } else { 0.0 },
                    );
                    let own = if input.pan_enabled { own } else { Offset::ZERO };
                    core.run.start(core, own, Some(sequence));
                }
            });
            drop(hold);
            if let Some(on_event) = core.on_event() {
                failure.contain(|| {
                    on_event(
                        ctx,
                        SceneEvent::Ended {
                            reason: GestureEndReason::Completed,
                            velocity: details.focal_velocity,
                            scale_velocity: details.velocity,
                        },
                    );
                });
            }
            failure.resume();
        };

        let cancel_core = Rc::clone(&core);
        let on_cancel = move |ctx: &mut EventContext<'_>| {
            let core = &cancel_core;
            let hold = core.hold.take();
            core.run.cancel();
            core.gesture.reset();
            core.gesture.native.set(false);
            core.leaf.cancel();
            let stretch = core.stretch();
            if !stretch.is_rest() {
                core.run.snap_back(core, Motion::Release(stretch), None);
            }
            drop(hold);
            if let Some(on_event) = core.on_event() {
                on_event(
                    ctx,
                    SceneEvent::Ended {
                        reason: GestureEndReason::Cancelled,
                        velocity: Velocity::ZERO,
                        scale_velocity: 0.0,
                    },
                );
            }
        };

        // Reject an idle native claimant before it can mutate its actor.
        // Once admitted, GestureDetector owns the source through terminal.
        let admission_core = Rc::clone(&core);
        let native_admission = move |event: &PanZoomEvent, translation: Offset<f64>| {
            let core = &admission_core;
            let input = core.input.get();
            let PanZoomPhase::Update(transform) = event.phase else {
                return false;
            };
            // Translation is the focal point moving since Start
            // (ADR-0217 §4).
            let point = event.position.get();
            let pan = if input.pan_enabled {
                match input.pan_axis {
                    PanAxis::Horizontal => align_to_axis(translation, Axis::Horizontal),
                    PanAxis::Vertical => align_to_axis(translation, Axis::Vertical),
                    PanAxis::Aligned if translation != Offset::ZERO => {
                        align_to_axis(translation, dominant_axis(translation))
                    }
                    _ => translation,
                }
            } else {
                Offset::ZERO
            };
            let before = core.base();
            core.after(SceneStep::Pinch {
                focal: Offset::new(point.x, point.y),
                pan,
                log_scale: if input.scale_enabled {
                    transform.scale().ln()
                } else {
                    0.0
                },
                turn: if input.rotation_enabled {
                    transform.rotation()
                } else {
                    0.0
                },
            })
            .is_some_and(|taken| taken.place != before)
        };

        // -- Wheel (Listener::on_scroll_claim) -------------------------
        //
        // The scene goes through the arbitrated claim walk rather than
        // acting on the raw pointer signal: acting directly would make a
        // scene nested in a scrollable both zoom and scroll on one wheel
        // tick. When the tick will actually zoom or pan, the scene
        // claims it and the outer scrollable stays still.
        let wheel_core = Rc::clone(&core);
        let wheel_writer = self.writer.clone();
        let wheel_preferences = self.wheel_preferences.clone();
        let scroll_claim = move |data: &ScrollEvent| {
            wheel_writer.write(|ctx| {
                let core = &wheel_core;
                if core.input.get().wheel_scale_gate == WheelScaleGate::CtrlWheel
                    && !data.modifiers.contains(Modifiers::CONTROL)
                {
                    let panned = core.wheel_pan(data, wheel_preferences.as_ref());
                    core.leaf.wheel_latch();
                    return if panned {
                        EventPropagation::Stop
                    } else {
                        EventPropagation::Continue
                    };
                }
                wheel_zoom(core, ctx, data)
            })
        };

        // Panning and zooming are recognized as one gesture, whichever of them the scene lets through.
        let mut told = PointerGestures::NONE;
        if input.pan_enabled {
            told |= PointerGestures::DRAG;
        }
        if input.scale_enabled || input.rotation_enabled {
            told |= PointerGestures::MULTIPOINT;
        }
        let mut recognized = GestureDetector::new()
            .told_gestures(told)
            .behavior(HitTestBehavior::Opaque)
            .transform(
                TransformSlot::new()
                    .start_mode(ScaleStartMode::PanOrScale)
                    .native_admission(native_admission)
                    .on_start(on_start)
                    .on_update(on_update)
                    .on_end(on_end)
                    .on_cancel(on_cancel),
            );
        // Mounted whether it hears a double tap or not, and with something over the scene or not:
        // the state of what is in the scene outlives a change of either.
        let mut scene = GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .child(view.scene.clone());
        if input.double_tap_zoom {
            // On the scene alone: a tap on what lies over it waits for no second one.
            scene = double_tapped(&core, scene);
            // A trackpad's smart zoom is the same gesture, and holds back no tap.
            let zoom_core = Rc::clone(&core);
            recognized = recognized.on_smart_zoom(move |ctx, details| {
                zoom_core.focal_hint.set(Some(details.local_position));
                double_tap(&zoom_core, ctx);
            });
        }
        let mut layers = vec![scene.boxed()];
        layers.extend((view.over.clone()).map(|over| Positioned::fill(over).boxed()));
        // The scene is laid out as it is alone.
        let layers = Stack::new(layers).fit(StackFit::Passthrough);
        let reveal = Rc::clone(&self.reveal) as SharedRevealTarget;
        let recognized = recognized.child(FocusRevealScope::new(reveal, layers));

        let down_core = Rc::clone(&core);
        let listener = Listener::new()
            .on_pointer_down(move |_, dispatch| {
                if let PointerEvent::Down(press) = dispatch.local {
                    down_core.leaf.device.set(Some(ScrollDevice::Pointer {
                        kind: press.pointer.kind,
                        device: press.pointer.device,
                    }));
                }
                down_core.controller().stop();
            })
            // Fingers resting on a touchpad stop the inertia, as a press does.
            .on_pointer_signal({
                let core = Rc::clone(&core);
                move |_, dispatch| {
                    if let PointerEvent::TouchpadHold(hold) = dispatch.local
                        && hold.phase == TouchpadHoldPhase::Begin
                    {
                        core.controller().stop();
                    }
                }
            })
            .on_scroll_claim(scroll_claim)
            .child(recognized);
        AnchoredBox::new(core.leaf.plane.anchor(), listener).boxed()
    }

    pub(super) fn bind_animation_registry(&mut self, ctx: &dyn LifecycleContext) {
        let incoming = AnimationRegistryScope::maybe_of(ctx);
        if AnimationRegistryScope::same_registry(self.clock.as_ref(), incoming.as_ref()) {
            return;
        }
        self.clock.clone_from(&incoming);
        let run = &self.core.run;
        let outgoing = run.clock.replace(incoming);
        drop(outgoing);
        run.clock_bound.set(false);
        run.stop(ScrollEndReason::Cancelled);
        let rebound = self.controller.rebind(self.clock.as_ref());
        run.clock_bound.set(self.controller.is_bound());
        if let Err(error) = rebound {
            tracing::error!(%error, "the gestures of a scene lost their frame registry");
        }
    }
}

/// `scene`, on which a double tap is what the rules of the scene make of it.
fn double_tapped<R: SceneRules>(
    core: &Rc<MountedScene<R>>,
    scene: GestureDetector,
) -> GestureDetector {
    // With scaling off a double tap does no more than a command, which offers itself while it
    // applies.
    let told = if core.input.get().scale_enabled {
        PointerGestures::DOUBLE_TAP
    } else {
        PointerGestures::NONE
    };
    let hint_core = Rc::clone(core);
    let tap_core = Rc::clone(core);
    (scene.told_gestures(told))
        .on_double_tap_down(move |_ctx, details| {
            hint_core.focal_hint.set(Some(details.local_position));
        })
        .on_double_tap(move |ctx| double_tap(&tap_core, ctx))
}

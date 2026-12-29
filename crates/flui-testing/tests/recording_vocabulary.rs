//! The recording DTO keeps up with the vocabulary (ADR-0215 §2): every
//! variant in the generated table has a sample here, and every sample
//! survives a write and a read unchanged.

use std::num::{NonZeroI32, NonZeroU8, NonZeroU64};
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{
    DevicePixelRatio, DeviceSize, EdgeInsets, Offset, Point, Rect, Size, WindowMetrics,
};
use flui_foundation::{DataTransferId, PopupId};
use flui_interaction::gesture::GestureDisposition;
use flui_platform::Availability;
use flui_platform::PointerFrame;
use flui_platform::input::capabilities::{InputCapabilities, PointerKindSet};
use flui_platform::input::keyboard::{
    Code, ImeComposition, Key, KeyEvent, KeyPress, KeyState, Location, Modifiers, NamedKey,
};
use flui_platform::input::pointer::{
    ButtonChange, CancelReason, ContactSize, DeviceId, HoverDistance, MotionAcceleration,
    MotionDelta, PanZoomEvent, PanZoomPhase, PanZoomTransform, PenOrientation, PenTool,
    PointerButton, PointerButtons, PointerCancel, PointerDeviceChange, PointerEvent, PointerId,
    PointerKind, PointerMove, PointerPosition, PointerPress, PointerRelease, PointerRole,
    PointerSample, PointerSignal, PointerSource, Pressure, RawMotion, ScrollDelta, ScrollEvent,
    ScrollInversion, ScrollPhase, ScrollPrecision, ScrollUnit, SmartZoomEvent, SwipeOffset,
    TangentialPressure, TouchpadHoldEvent, TouchpadHoldPhase, TouchpadSwipeEvent,
    TouchpadSwipePhase, Twist,
};
use flui_platform::transfer::data::{
    DataTransferOffer, Mime, RepresentationDescriptor, TransferActions, TransferFormat,
};
use flui_platform::{
    Brightness, DragDropEvent, EventTime, GesturePreferences, HourCycle, ImeEvent, InsetCurve,
    InsetMotion, KeyboardPlacement, Locale, MeasurementSystem, MotionPreference,
    NativeMouseGeometry, NativeTouchGeometry, NumberingSystem, PlatformInput, RegionOverride,
    RegionalFormats, ScrollBarPreferences, ScrollBarVisibility, ScrollTrackClick, SoftKeyboard,
    SrgbColor, SubpixelOrder, SystemPreferences, TextSmoothing, TextWeightPreference, Weekday,
    WheelPreferences, WheelStep, WindowExecutionState, WindowId, WindowInsets,
};
use flui_runtime::owner::{InputOutcome, WindowObservation};
use flui_runtime::{
    DeadlineRow, DecisionRow, HostInput, InputRecord, InputRow, PreferencesRow, RecordedMember,
    RecordedSequence, RecordedSurface,
};
use flui_testing::recording::{
    Privacy, RecordingClock, RecordingHeader, RecordingReader, RecordingWriter,
};

#[path = "generated/recording_variants.rs"]
#[rustfmt::skip]
mod generated;

fn at(nanos: u64) -> EventTime {
    EventTime::from_nanos(nanos)
}

fn row(input: HostInput, outcome: InputOutcome) -> InputRecord {
    InputRecord::Input(InputRow::new(
        WindowId::try_from_raw(1).expect("a nonzero window id"),
        at(5),
        at(9),
        input,
        outcome,
    ))
}

fn host(input: HostInput) -> InputRecord {
    row(input, InputOutcome::Handled)
}

fn platform(input: PlatformInput) -> InputRecord {
    host(HostInput::Platform(input))
}

fn pointer_event(event: PointerEvent) -> InputRecord {
    platform(PlatformInput::Pointer(event))
}

fn info(kind: PointerKind, role: PointerRole) -> PointerSource {
    PointerSource::new(PointerId::try_from(4_u64).expect("nonzero"), kind)
        .with_device(DeviceId::try_from(9_u64).expect("nonzero"))
        .with_role(role)
}

fn touch() -> PointerSource {
    info(PointerKind::Touch, PointerRole::Primary)
}

fn position(x: f64, y: f64) -> PointerPosition {
    PointerPosition::try_new(Point::new(x, y)).expect("finite")
}

/// A sample with every sensor a pen reports.
fn rich_sample(t: u64) -> PointerSample {
    PointerSample::new(at(t), position(1.25, -3.5))
        .with_pressure(Pressure::try_new(0.5).expect("in range"))
        .with_tangential_pressure(TangentialPressure::try_new(-0.25).expect("in range"))
        .with_orientation(PenOrientation::try_new(0.75, 1.5).expect("in range"))
        .with_twist(Twist::try_new(2.0).expect("in range"))
        .with_hover_distance(HoverDistance::try_new(0.125).expect("in range"))
        .with_contact_size(ContactSize::try_new(Size::new(3.0, 4.5)).expect("in range"))
}

fn plain_sample(t: u64) -> PointerSample {
    PointerSample::new(at(t), position(10.0, 20.0))
}

fn press(pointer: PointerSource) -> PointerPress {
    PointerPress::new(
        pointer,
        PointerButton::SECONDARY,
        PointerButtons::only(PointerButton::PRIMARY),
        rich_sample(10),
    )
    .with_modifiers(Modifiers::SHIFT | Modifiers::CAPS_LOCK)
    .with_click_count(NonZeroU8::new(2).expect("nonzero"))
    .with_first_click()
}

fn release(pointer: PointerSource) -> PointerRelease {
    PointerRelease::new(
        pointer,
        PointerButton::BACK,
        PointerButtons::NONE.with(PointerButton::BACK),
        plain_sample(11),
    )
}

fn down_with(pointer: PointerSource) -> InputRecord {
    pointer_event(PointerEvent::Down(press(pointer)))
}

fn signal(pointer: PointerSource) -> PointerSignal {
    PointerSignal::new(pointer, at(12)).with_position(position(0.5, 0.25))
}

fn cancel(reason: CancelReason) -> InputRecord {
    pointer_event(PointerEvent::Cancel(PointerCancel::new(
        touch(),
        at(13),
        reason,
    )))
}

fn scroll(unit: ScrollUnit, precision: ScrollPrecision, phase: Option<ScrollPhase>) -> InputRecord {
    let mut event = ScrollEvent::new(
        info(PointerKind::Mouse, PointerRole::Primary),
        at(14),
        position(5.0, 6.0),
        ScrollDelta::try_new(unit, -1.5, 3.0).expect("finite"),
    )
    .with_precision(precision)
    .with_modifiers(Modifiers::CONTROL);
    if let Some(phase) = phase {
        event = event.with_phase(phase);
    }
    pointer_event(PointerEvent::Scroll(event))
}

fn pan_zoom(phase: PanZoomPhase) -> InputRecord {
    pointer_event(PointerEvent::PanZoom(
        PanZoomEvent::new(touch(), at(15), position(7.0, 8.0), phase)
            .with_modifiers(Modifiers::META),
    ))
}

fn hold(phase: TouchpadHoldPhase) -> InputRecord {
    pointer_event(PointerEvent::TouchpadHold(
        TouchpadHoldEvent::new(touch(), at(18), position(2.5, 4.0), phase)
            .with_modifiers(Modifiers::SHIFT),
    ))
}

fn swipe(phase: TouchpadSwipePhase) -> InputRecord {
    pointer_event(PointerEvent::TouchpadSwipe(
        TouchpadSwipeEvent::new(
            touch(),
            at(19),
            position(6.0, 1.5),
            NonZeroU8::new(3).expect("nonzero"),
            phase,
        )
        .with_modifiers(Modifiers::CONTROL),
    ))
}

fn key(state: KeyState, key: Key, location: Location) -> InputRecord {
    platform(PlatformInput::Keyboard(
        KeyEvent::new(state, key, Code::KeyA, at(17))
            .with_location(location)
            .with_modifiers(Modifiers::ALT | Modifiers::FN_LOCK)
            .with_composition(ImeComposition::Active),
    ))
}

fn plain_key(state: KeyState) -> InputRecord {
    key(state, Key::Named(NamedKey::Enter), Location::Standard)
}

fn composing_key(composition: ImeComposition) -> InputRecord {
    platform(PlatformInput::Keyboard(
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::character("é"),
            Code::Quote,
            at(18),
        )
        .with_composition(composition),
    ))
}

fn ime(event: ImeEvent) -> InputRecord {
    platform(PlatformInput::Ime(event))
}

fn transfer_id() -> DataTransferId {
    DataTransferId::new_gen(
        3,
        flui_foundation::generation::Generation::FIRST
            .next()
            .expect("generation two"),
    )
}

fn entered(format: TransferFormat) -> InputRecord {
    platform(PlatformInput::DragDrop(DragDropEvent::Entered {
        offer: DataTransferOffer::new(
            transfer_id(),
            Arc::from([RepresentationDescriptor {
                format,
                declared_len: Some(128),
            }]),
        ),
        allowed: TransferActions::COPY | TransferActions::LINK,
        position: Some(Point::new(1.0, 2.0)),
    }))
}

fn capabilities(availability: Availability) -> InputRecord {
    platform(PlatformInput::Capabilities(
        InputCapabilities::builder()
            .pen(availability)
            .precise_scroll(Availability::Native)
            .trackpad_gestures(Availability::Emulated)
            .touchpad_hold(Availability::Native)
            .touchpad_swipe(Availability::Unavailable)
            .first_click(Availability::Native)
            .native_views(Availability::Native)
            .present(PointerKindSet::TOUCH | PointerKindSet::PEN)
            .build(),
    ))
}

fn window(observation: WindowObservation) -> InputRecord {
    host(HostInput::Window(observation))
}

fn execution(state: WindowExecutionState) -> InputRecord {
    window(WindowObservation::Snapshot {
        execution: state,
        focused: true,
        visible: false,
    })
}

fn preferences(values: SystemPreferences) -> InputRecord {
    InputRecord::Preferences(PreferencesRow::new(7, Arc::new(values)))
}

/// Preferences with every field observed.
fn full_preferences() -> SystemPreferences {
    let ratio = DevicePixelRatio::try_new(1.5).expect("positive");
    SystemPreferences::default()
        .with_text_scale(1.25)
        .expect("in range")
        .with_motion(MotionPreference::Reduce)
        .with_high_contrast(true)
        .with_haptics(false)
        .with_energy_saver(Some(true))
        .with_text_weight(TextWeightPreference::Bold)
        .with_text_smoothing(TextSmoothing::Subpixel {
            order: Some(SubpixelOrder::Bgr),
        })
        .with_locales(vec![
            Locale::en_us(),
            Locale::from_language_tag("ar-EG").expect("tag"),
        ])
        .with_regional(
            RegionalFormats::default()
                .with_first_weekday(Weekday::Monday)
                .with_hour_cycle(HourCycle::H23)
                .with_measurement(MeasurementSystem::Metric)
                .with_numbering(NumberingSystem::try_new("arab").expect("valid"))
                .with_region(RegionOverride::try_new("GB").expect("valid")),
        )
        .with_gestures(
            GesturePreferences::default()
                .with_double_click_interval(Duration::from_millis(500))
                .with_double_tap_interval(Duration::from_millis(300))
                .with_long_press_timeout(Duration::from_millis(450))
                .with_native_mouse_geometry(
                    NativeMouseGeometry::try_new(Size::new(4, 4), Size::new(2, 3), ratio)
                        .expect("valid"),
                )
                .with_native_touch_geometry(
                    NativeTouchGeometry::try_new(8, 100, 50, 8000, ratio).expect("valid"),
                ),
        )
        .with_wheel(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(3))
                .with_horizontal_characters(2),
        )
        .with_accent_color(Some(SrgbColor::from_rgba8(0, 120, 215, 255)))
        .with_scroll_bars(
            ScrollBarPreferences::default()
                .with_visibility(ScrollBarVisibility::Always)
                .with_track_click(ScrollTrackClick::JumpToSpot),
        )
}

fn action(action: accesskit::Action, data: Option<accesskit::ActionData>) -> InputRecord {
    host(HostInput::Accessibility(accesskit::ActionRequest {
        action,
        target_tree: accesskit::TreeId(accesskit::Uuid::from_u128(
            0x0123_4567_89ab_cdef_0123_4567_89ab_cdef,
        )),
        target_node: accesskit::NodeId(42),
        data,
    }))
}

fn decision(disposition: GestureDisposition) -> InputRecord {
    InputRecord::Decision(
        DecisionRow::new(
            WindowId::try_from_raw(2).expect("a nonzero window id"),
            PointerId::try_from(6_u64).expect("nonzero"),
            at(19),
            disposition,
            RecordedMember::new(NonZeroU64::new(3).expect("nonzero")),
        )
        .in_sequence(Some(RecordedSequence::new(
            NonZeroU64::new(11).expect("nonzero"),
        )))
        .with_member_type("flui_interaction::TapArenaMember"),
    )
}

/// The records that carry `variant` of `enumeration`.
#[expect(
    clippy::match_same_arms,
    clippy::too_many_lines,
    reason = "one arm per generated variant: rows that share a sample stay listed by name"
)]
fn sample(enumeration: &str, variant: &str) -> Option<Vec<InputRecord>> {
    use accesskit::{Action, ActionData};
    let one = |record| Some(vec![record]);
    match (enumeration, variant) {
        ("InputRecord", "Input") | ("HostInput", "Platform") | ("PlatformInput", "Pointer") => {
            one(down_with(touch()))
        }
        ("InputRecord", "Decision") => one(decision(GestureDisposition::Accepted)),
        ("InputRecord", "Deadline") => Some(vec![
            InputRecord::Deadline(
                DeadlineRow::new(
                    WindowId::try_from_raw(2).expect("a nonzero window id"),
                    Some(PointerId::try_from(6_u64).expect("nonzero")),
                    at(23),
                    RecordedMember::new(NonZeroU64::new(4).expect("nonzero")),
                )
                .in_sequence(Some(RecordedSequence::new(
                    NonZeroU64::new(11).expect("nonzero"),
                )))
                .with_member_type("flui_interaction::gesture::LongPressGestureRecognizer"),
            ),
            InputRecord::Deadline(DeadlineRow::new(
                WindowId::try_from_raw(2).expect("a nonzero window id"),
                None,
                at(24),
                RecordedMember::new(NonZeroU64::new(5).expect("nonzero")),
            )),
        ]),
        ("InputRecord", "Preferences") => one(preferences(full_preferences())),
        ("InputRecord", "Gap") => one(InputRecord::Gap { rows: 3 }),
        ("InputRecord", "End") => one(InputRecord::End { lost_rows: 3 }),
        ("HostInput", "Window") => one(window(WindowObservation::Moved)),
        ("HostInput", "Frame") => one(host(HostInput::Frame {
            vsync: at(16_666_667),
            target_present: Some(at(33_333_334)),
            interval: Some(
                flui_platform::RefreshPeriod::try_from(Duration::from_nanos(16_666_667))
                    .expect("a refresh period"),
            ),
            presented: Some(
                flui_runtime::ShownFrame::new(
                    flui_foundation::FrameEpoch::from_raw(7),
                    flui_foundation::SurfaceGeneration::from_raw(2),
                    at(9_000_000),
                )
                .refresh(
                    flui_platform::RefreshPeriod::try_from(Duration::from_nanos(16_666_667))
                        .expect("a refresh period"),
                ),
            ),
        })),
        ("HostInput", "Accessibility") => one(action(Action::Click, None)),
        ("HostInput", "AssistiveFocus") => Some(vec![
            host(HostInput::AssistiveFocus(Some(accesskit::NodeId(42)))),
            host(HostInput::AssistiveFocus(None)),
        ]),
        ("RecordedSurface", "Window") => one(row(
            HostInput::Platform(PlatformInput::Pointer(PointerEvent::Down(press(touch())))),
            InputOutcome::Handled,
        )),
        ("RecordedSurface", "Embedded") => one(InputRecord::Input(
            InputRow::new(
                WindowId::try_from_raw(1).expect("a nonzero window id"),
                at(5),
                at(9),
                HostInput::Platform(PlatformInput::Pointer(PointerEvent::Down(press(touch())))),
                InputOutcome::Handled,
            )
            .on_surface(RecordedSurface::Embedded(
                NonZeroU64::new(2).expect("nonzero"),
            ))
            .in_sequence(Some(RecordedSequence::new(
                NonZeroU64::new(7).expect("nonzero"),
            ))),
        )),
        ("RecordedSurface", "Popup") => one(InputRecord::Input(
            InputRow::new(
                WindowId::try_from_raw(1).expect("a nonzero window id"),
                at(5),
                at(9),
                HostInput::Platform(PlatformInput::Pointer(PointerEvent::Down(press(touch())))),
                InputOutcome::Handled,
            )
            .on_surface(RecordedSurface::Popup(PopupId::from_wire(
                NonZeroU64::new(2).expect("nonzero"),
            )))
            .in_sequence(Some(RecordedSequence::new(
                NonZeroU64::new(7).expect("nonzero"),
            ))),
        )),
        ("InputOutcome", "Handled") => one(host(HostInput::Frame {
            vsync: at(1),
            target_present: None,
            interval: None,
            presented: None,
        })),
        ("InputOutcome", "Unhandled") => one(row(
            HostInput::Platform(PlatformInput::Keyboard(KeyEvent::new(
                KeyState::Up,
                Key::Named(NamedKey::F4),
                Code::F4,
                at(1),
            ))),
            InputOutcome::Unhandled,
        )),
        ("InputOutcome", "Queued") => one(row(
            HostInput::Platform(PlatformInput::Ime(ImeEvent::Enabled)),
            InputOutcome::Queued,
        )),
        ("WindowObservation", "Metrics") => one(window(WindowObservation::Metrics(
            WindowMetrics::try_new(
                DeviceSize::new(1401, 1050),
                flui_foundation::geometry::DevicePixelRatio::try_new(1.75)
                    .expect("a ratio in range"),
            )
            .expect("valid metrics"),
        ))),
        ("WindowObservation", "Focus") => one(window(WindowObservation::Focus(false))),
        ("WindowObservation", "Visibility") => one(window(WindowObservation::Visibility(true))),
        ("WindowObservation", "Execution") => one(window(WindowObservation::Execution(
            WindowExecutionState::Suspended,
        ))),
        ("WindowObservation", "Snapshot") => one(execution(WindowExecutionState::Running)),
        ("WindowObservation", "Hover") => one(window(WindowObservation::Hover(true))),
        ("WindowObservation", "Moved") => one(window(WindowObservation::Moved)),
        ("WindowObservation", "Insets") => Some(vec![
            window(WindowObservation::Insets(
                WindowInsets::try_new(
                    EdgeInsets::new(44.0, 0.0, 34.0, 0.5),
                    SoftKeyboard::try_moving(
                        KeyboardPlacement::Docked {
                            inset: EdgeInsets::new(0.0, 0.0, 336.0, 0.0),
                        },
                        InsetMotion::try_new(
                            EdgeInsets::ZERO,
                            EventTime::from_nanos(1_000_000),
                            Duration::from_millis(250),
                            InsetCurve::SystemKeyboard,
                        )
                        .expect("a valid motion"),
                    )
                    .expect("a valid keyboard"),
                    EdgeInsets::new(0.0, 16.0, 20.0, 16.0),
                )
                .expect("valid insets"),
            )),
            // A floating keyboard keeps its frame and names no inset.
            window(WindowObservation::Insets(
                WindowInsets::ZERO.with_keyboard(
                    SoftKeyboard::try_at_rest(KeyboardPlacement::Floating {
                        // Corners that the frame's width and height do not add back to.
                        frame: Rect::from_ltrb(220.1, 24.9, 493.8, 105.8),
                    })
                    .expect("a valid keyboard"),
                ),
            )),
        ]),
        ("WindowObservation", "Brightness") => {
            one(window(WindowObservation::Brightness(Brightness::Dark)))
        }
        ("PlatformInput", "PointerFrame") => one(platform(PlatformInput::PointerFrame(
            PointerFrame::try_new(vec![
                PointerEvent::Down(press(touch())),
                PointerEvent::Down(press(info(PointerKind::Touch, PointerRole::Additional))),
            ])
            .expect("not empty"),
        ))),
        ("PlatformInput", "Keyboard") => one(plain_key(KeyState::Down(KeyPress::First))),
        ("PlatformInput", "Ime") => one(ime(ImeEvent::Enabled)),
        ("PlatformInput", "DragDrop") | ("DragDropEvent", "Entered") => {
            one(entered(TransferFormat::Text))
        }
        ("PlatformInput", "Capabilities") => one(capabilities(Availability::Native)),
        ("DragDropEvent", "Moved") => {
            one(platform(PlatformInput::DragDrop(DragDropEvent::Moved {
                id: transfer_id(),
                allowed: TransferActions::MOVE,
                position: Point::new(3.0, 4.0),
            })))
        }
        ("DragDropEvent", "Dropped") => {
            one(platform(PlatformInput::DragDrop(DragDropEvent::Dropped {
                id: transfer_id(),
                action: TransferActions::COPY,
                position: None,
            })))
        }
        ("DragDropEvent", "Exited") => {
            one(platform(PlatformInput::DragDrop(DragDropEvent::Exited {
                id: transfer_id(),
            })))
        }
        ("PointerEvent", "Down") => one(down_with(touch())),
        ("PointerEvent", "ButtonChange") | ("ButtonChange", "Pressed") => one(pointer_event(
            PointerEvent::ButtonChange(ButtonChange::Pressed(press(touch()))),
        )),
        ("ButtonChange", "Released") => one(pointer_event(PointerEvent::ButtonChange(
            ButtonChange::Released(release(touch())),
        ))),
        ("PointerEvent", "Up") => one(pointer_event(PointerEvent::Up(release(touch())))),
        ("PointerEvent", "Move") => one(pointer_event(PointerEvent::Move(
            PointerMove::new(
                touch(),
                PointerButtons::only(PointerButton::PRIMARY),
                rich_sample(30),
            )
            .with_modifiers(Modifiers::SYMBOL)
            .with_coalesced(vec![plain_sample(20), plain_sample(25)])
            .with_predicted(vec![plain_sample(35)]),
        ))),
        ("PointerEvent", "Cancel") => one(cancel(CancelReason::Platform)),
        ("PointerEvent", "Enter") => one(pointer_event(PointerEvent::Enter(signal(touch())))),
        ("PointerEvent", "Leave") => one(pointer_event(PointerEvent::Leave(PointerSignal::new(
            touch(),
            at(12),
        )))),
        ("PointerEvent", "Scroll") => {
            one(scroll(ScrollUnit::Pixels, ScrollPrecision::Precise, None))
        }
        ("PointerEvent", "TouchpadHold") => one(hold(TouchpadHoldPhase::Begin)),
        ("PointerEvent", "PanZoom") => one(pan_zoom(PanZoomPhase::Start)),
        ("PointerEvent", "TouchpadSwipe") => one(swipe(TouchpadSwipePhase::Start)),
        ("PointerEvent", "SmartZoom") => one(pointer_event(PointerEvent::SmartZoom(
            SmartZoomEvent::new(touch(), at(16), position(9.0, 10.0)),
        ))),
        ("PointerEvent", "RawMotion") | ("MotionAcceleration", "None") => {
            one(pointer_event(PointerEvent::RawMotion(
                RawMotion::new(
                    info(PointerKind::Mouse, PointerRole::Primary),
                    at(17),
                    MotionDelta::try_new(-4.0, 2.5).expect("finite"),
                    MotionAcceleration::None,
                )
                .with_position(position(11.0, 12.0)),
            )))
        }
        ("MotionAcceleration", "System") => {
            one(pointer_event(PointerEvent::RawMotion(RawMotion::new(
                info(PointerKind::Mouse, PointerRole::Primary),
                at(18),
                MotionDelta::try_new(0.5, 0.0).expect("finite"),
                MotionAcceleration::System,
            ))))
        }
        ("PointerEvent", "DeviceAdded") => one(pointer_event(PointerEvent::DeviceAdded(
            PointerDeviceChange::new(
                DeviceId::try_from(9_u64).expect("nonzero"),
                PointerKind::Pen {
                    tool: PenTool::Eraser,
                },
                at(41),
            ),
        ))),
        ("PointerEvent", "DeviceRemoved") => one(pointer_event(PointerEvent::DeviceRemoved(
            PointerDeviceChange::new(DeviceId::KEYBOARD, PointerKind::Virtual, at(42)),
        ))),
        ("PointerKind", "Mouse") => one(down_with(info(PointerKind::Mouse, PointerRole::Primary))),
        ("PointerKind", "Touch") => one(down_with(touch())),
        ("PointerKind", "Pen") | ("PenTool", "Tip") => one(down_with(info(
            PointerKind::Pen { tool: PenTool::Tip },
            PointerRole::Primary,
        ))),
        ("PenTool", "Eraser") => one(down_with(info(
            PointerKind::Pen {
                tool: PenTool::Eraser,
            },
            PointerRole::Additional,
        ))),
        ("PointerKind", "Trackpad") => one(pan_zoom(PanZoomPhase::End)),
        ("PointerKind", "Virtual") => {
            one(down_with(info(PointerKind::Virtual, PointerRole::Primary)))
        }
        ("PointerKind", "Unknown") => one(down_with(info(
            PointerKind::Unknown,
            PointerRole::Additional,
        ))),
        ("PointerRole", "Primary") => one(down_with(touch())),
        ("PointerRole", "Additional") => {
            one(down_with(info(PointerKind::Touch, PointerRole::Additional)))
        }
        ("CancelReason", "Platform") => one(cancel(CancelReason::Platform)),
        ("CancelReason", "CaptureLost") => one(cancel(CancelReason::CaptureLost)),
        ("CancelReason", "FocusLost") => one(cancel(CancelReason::FocusLost)),
        ("CancelReason", "DeviceRemoved") => one(cancel(CancelReason::DeviceRemoved)),
        ("CancelReason", "InvalidInput") => one(cancel(CancelReason::InvalidInput)),
        ("CancelReason", "Claimed") => one(cancel(CancelReason::Claimed)),
        ("CancelReason", "Superseded") => one(cancel(CancelReason::Superseded)),
        ("ScrollUnit", "Lines") => one(scroll(ScrollUnit::Lines, ScrollPrecision::Notched, None)),
        ("ScrollUnit", "Pixels") => one(scroll(ScrollUnit::Pixels, ScrollPrecision::Unknown, None)),
        ("ScrollUnit", "Pages") => one(scroll(ScrollUnit::Pages, ScrollPrecision::Notched, None)),
        ("ScrollUnit", "Detents") => {
            one(scroll(ScrollUnit::Detents, ScrollPrecision::Notched, None))
        }
        ("ScrollPrecision", "Unknown") => {
            one(scroll(ScrollUnit::Pixels, ScrollPrecision::Unknown, None))
        }
        ("ScrollPrecision", "Notched") => {
            one(scroll(ScrollUnit::Lines, ScrollPrecision::Notched, None))
        }
        ("ScrollPrecision", "Precise") => {
            one(scroll(ScrollUnit::Pixels, ScrollPrecision::Precise, None))
        }
        ("ScrollInversion", direction) => {
            let direction = match direction {
                "Unknown" => ScrollInversion::Unknown,
                "FromDevice" => ScrollInversion::FromDevice,
                "InvertedFromDevice" => ScrollInversion::InvertedFromDevice,
                _ => return None,
            };
            one(pointer_event(PointerEvent::Scroll(
                ScrollEvent::new(
                    touch(),
                    at(14),
                    position(5.0, 6.0),
                    ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, -3.0).expect("finite"),
                )
                .with_inversion(direction),
            )))
        }
        ("ScrollPhase", phase) => {
            let phase = match phase {
                "Began" => ScrollPhase::Began,
                "Changed" => ScrollPhase::Changed,
                "Ended" => ScrollPhase::Ended,
                "Cancelled" => ScrollPhase::Cancelled,
                "MomentumBegan" => ScrollPhase::MomentumBegan,
                "MomentumChanged" => ScrollPhase::MomentumChanged,
                "MomentumEnded" => ScrollPhase::MomentumEnded,
                _ => return None,
            };
            one(scroll(
                ScrollUnit::Pixels,
                ScrollPrecision::Precise,
                Some(phase),
            ))
        }
        ("PanZoomPhase", "Start") => one(pan_zoom(PanZoomPhase::Start)),
        ("PanZoomPhase", "Update") => one(pan_zoom(PanZoomPhase::Update(
            PanZoomTransform::try_new(1.5, -0.25).expect("valid"),
        ))),
        ("PanZoomPhase", "End") => one(pan_zoom(PanZoomPhase::End)),
        ("PanZoomPhase", "Cancelled") => one(pan_zoom(PanZoomPhase::Cancelled)),
        ("TouchpadHoldPhase", "Begin") => one(hold(TouchpadHoldPhase::Begin)),
        ("TouchpadHoldPhase", "End") => one(hold(TouchpadHoldPhase::End)),
        ("TouchpadHoldPhase", "Cancelled") => one(hold(TouchpadHoldPhase::Cancelled)),
        ("TouchpadSwipePhase", "Start") => one(swipe(TouchpadSwipePhase::Start)),
        ("TouchpadSwipePhase", "Update") => one(swipe(TouchpadSwipePhase::Update(
            SwipeOffset::try_new(Offset::new(-42.5, 3.25)).expect("finite"),
        ))),
        ("TouchpadSwipePhase", "End") => one(swipe(TouchpadSwipePhase::End)),
        ("TouchpadSwipePhase", "Cancelled") => one(swipe(TouchpadSwipePhase::Cancelled)),
        ("Key", "Character") => one(key(
            KeyState::Down(KeyPress::AutoRepeat),
            Key::character("ß"),
            Location::Left,
        )),
        ("Key", "Named") => one(plain_key(KeyState::Down(KeyPress::First))),
        ("Key", "Dead") => Some(vec![
            key(
                KeyState::Down(KeyPress::First),
                Key::Dead(Some('´')),
                Location::Standard,
            ),
            key(KeyState::Up, Key::Dead(None), Location::Standard),
        ]),
        ("KeyPress", "First") => one(plain_key(KeyState::Down(KeyPress::First))),
        ("KeyPress", "AutoRepeat") => one(plain_key(KeyState::Down(KeyPress::AutoRepeat))),
        ("KeyPress", "Unpaired") => one(platform(PlatformInput::Keyboard(KeyEvent::new(
            KeyState::Down(KeyPress::Unpaired),
            Key::character("é"),
            Code::Unidentified,
            at(18),
        )))),
        ("KeyState", "Down") => one(plain_key(KeyState::Down(KeyPress::First))),
        ("KeyState", "Up") => one(plain_key(KeyState::Up)),
        ("Location", location) => {
            let location = match location {
                "Standard" => Location::Standard,
                "Left" => Location::Left,
                "Right" => Location::Right,
                "Numpad" => Location::Numpad,
                _ => return None,
            };
            one(key(
                KeyState::Down(KeyPress::First),
                Key::Named(NamedKey::Shift),
                location,
            ))
        }
        ("ImeComposition", "Inactive") => one(composing_key(ImeComposition::Inactive)),
        ("ImeComposition", "Active") => one(composing_key(ImeComposition::Active)),
        ("ImeEvent", "Enabled") => one(ime(ImeEvent::Enabled)),
        ("ImeEvent", "Preedit") => Some(vec![
            ime(ImeEvent::Preedit {
                text: "かな".to_owned(),
                cursor: Some((3, 6)),
            }),
            ime(ImeEvent::Preedit {
                text: String::new(),
                cursor: None,
            }),
        ]),
        ("ImeEvent", "Commit") => one(ime(ImeEvent::Commit("漢字".to_owned()))),
        ("ImeEvent", "Disabled") => one(ime(ImeEvent::Disabled)),
        ("TransferFormat", "Text") => one(entered(TransferFormat::Text)),
        ("TransferFormat", "Html") => one(entered(TransferFormat::Html)),
        ("TransferFormat", "UriList") => one(entered(TransferFormat::UriList)),
        ("TransferFormat", "Image") => one(entered(TransferFormat::Image {
            mime: Mime::new("image/png"),
        })),
        ("TransferFormat", "Custom") => one(entered(TransferFormat::Custom {
            mime: Mime::new("application/x-flui; v=\"2\""),
        })),
        ("Availability", "Native") => one(capabilities(Availability::Native)),
        ("Availability", "Emulated") => one(capabilities(Availability::Emulated)),
        ("Availability", "Unavailable") => one(capabilities(Availability::Unavailable)),
        ("WindowExecutionState", "Running") => one(execution(WindowExecutionState::Running)),
        ("WindowExecutionState", "Suspended") => one(execution(WindowExecutionState::Suspended)),
        ("WindowExecutionState", "Detached") => one(execution(WindowExecutionState::Detached)),
        ("Brightness", "Light") => one(window(WindowObservation::Brightness(Brightness::Light))),
        ("Brightness", "Dark") => one(window(WindowObservation::Brightness(Brightness::Dark))),
        ("MotionPreference", "NoPreference") => one(preferences(
            SystemPreferences::default().with_motion(MotionPreference::NoPreference),
        )),
        ("MotionPreference", "Reduce") => one(preferences(full_preferences())),
        ("MotionPreference", "Scaled") => one(preferences(
            SystemPreferences::default()
                .with_motion(MotionPreference::from_duration_scale(0.5).expect("valid")),
        )),
        ("TextWeightPreference", "NoPreference") => one(preferences(
            SystemPreferences::default().with_text_weight(TextWeightPreference::NoPreference),
        )),
        ("TextWeightPreference", "Bold") => one(preferences(full_preferences())),
        ("TextWeightPreference", "Adjustment") => {
            one(preferences(SystemPreferences::default().with_text_weight(
                TextWeightPreference::Adjustment(NonZeroI32::new(-100).expect("nonzero")),
            )))
        }
        ("WheelStep", "Lines") => one(preferences(full_preferences())),
        ("WheelStep", "Page") => one(preferences(
            SystemPreferences::default()
                .with_wheel(WheelPreferences::default().with_vertical(WheelStep::Page)),
        )),
        ("ScrollBarVisibility", "WhenScrolling") => {
            one(preferences(SystemPreferences::default().with_scroll_bars(
                ScrollBarPreferences::default().with_visibility(ScrollBarVisibility::WhenScrolling),
            )))
        }
        ("ScrollBarVisibility", "Always") | ("ScrollTrackClick", "JumpToSpot") => {
            one(preferences(full_preferences()))
        }
        ("ScrollTrackClick", "Page") => {
            one(preferences(SystemPreferences::default().with_scroll_bars(
                ScrollBarPreferences::default().with_track_click(ScrollTrackClick::Page),
            )))
        }
        ("Weekday", name) => {
            let day = Weekday::ALL
                .into_iter()
                .find(|day| format!("{day:?}") == name)?;
            one(preferences(SystemPreferences::default().with_regional(
                RegionalFormats::default().with_first_weekday(day),
            )))
        }
        ("HourCycle", name) => {
            let cycle = HourCycle::ALL
                .into_iter()
                .find(|cycle| format!("{cycle:?}") == name)?;
            one(preferences(SystemPreferences::default().with_regional(
                RegionalFormats::default().with_hour_cycle(cycle),
            )))
        }
        ("MeasurementSystem", name) => {
            let system = MeasurementSystem::ALL
                .into_iter()
                .find(|system| format!("{system:?}") == name)?;
            one(preferences(SystemPreferences::default().with_regional(
                RegionalFormats::default().with_measurement(system),
            )))
        }
        ("GestureDisposition", "Accepted") => one(decision(GestureDisposition::Accepted)),
        ("GestureDisposition", "Rejected") => one(decision(GestureDisposition::Rejected)),
        ("accesskit::Action", name) => {
            let action = [
                Action::Click,
                Action::Focus,
                Action::Blur,
                Action::Collapse,
                Action::Expand,
                Action::CustomAction,
                Action::Decrement,
                Action::Increment,
                Action::HideTooltip,
                Action::ShowTooltip,
                Action::ReplaceSelectedText,
                Action::ScrollDown,
                Action::ScrollLeft,
                Action::ScrollRight,
                Action::ScrollUp,
                Action::ScrollIntoView,
                Action::ScrollToPoint,
                Action::SetScrollOffset,
                Action::SetTextSelection,
                Action::SetSequentialFocusNavigationStartingPoint,
                Action::SetValue,
                Action::ShowContextMenu,
            ]
            .into_iter()
            .find(|action| format!("{action:?}") == name)?;
            one(self::action(action, None))
        }
        ("accesskit::ActionData", data) => {
            let data = match data {
                "CustomAction" => ActionData::CustomAction(-3),
                "Value" => ActionData::Value("café".into()),
                "NumericValue" => ActionData::NumericValue(0.1),
                "ScrollUnit" => ActionData::ScrollUnit(accesskit::ScrollUnit::Page),
                "ScrollHint" => ActionData::ScrollHint(accesskit::ScrollHint::TopLeft),
                "ScrollToPoint" => ActionData::ScrollToPoint(accesskit::Point { x: 1.5, y: -2.0 }),
                "SetScrollOffset" => {
                    ActionData::SetScrollOffset(accesskit::Point { x: 0.0, y: 300.25 })
                }
                "SetTextSelection" => ActionData::SetTextSelection(accesskit::TextSelection {
                    anchor: accesskit::TextPosition {
                        node: accesskit::NodeId(5),
                        character_index: 2,
                    },
                    focus: accesskit::TextPosition {
                        node: accesskit::NodeId(6),
                        character_index: 0,
                    },
                }),
                _ => return None,
            };
            one(action(Action::SetValue, Some(data)))
        }
        ("accesskit::ScrollUnit", "Item") => one(action(
            Action::ScrollDown,
            Some(ActionData::ScrollUnit(accesskit::ScrollUnit::Item)),
        )),
        ("accesskit::ScrollUnit", "Page") => one(action(
            Action::ScrollDown,
            Some(ActionData::ScrollUnit(accesskit::ScrollUnit::Page)),
        )),
        ("accesskit::ScrollHint", hint) => {
            let hint = [
                accesskit::ScrollHint::TopLeft,
                accesskit::ScrollHint::BottomRight,
                accesskit::ScrollHint::TopEdge,
                accesskit::ScrollHint::BottomEdge,
                accesskit::ScrollHint::LeftEdge,
                accesskit::ScrollHint::RightEdge,
            ]
            .into_iter()
            .find(|candidate| format!("{candidate:?}") == hint)?;
            one(action(
                Action::ScrollIntoView,
                Some(ActionData::ScrollHint(hint)),
            ))
        }
        _ => None,
    }
}

/// `records` written with text kept and read back.
fn round_trip(records: &[InputRecord]) -> Vec<InputRecord> {
    let mut header = RecordingHeader::new(RecordingClock::Monotonic);
    header.privacy = Privacy::KeepText;
    let mut writer = RecordingWriter::try_new(Vec::new(), &header).expect("header");
    for record in records {
        writer.write(record).expect("row");
    }
    let bytes = writer.finish().expect("flush");
    RecordingReader::try_new(&bytes[..])
        .expect("header")
        .map(|row| row.expect("every row reads back").record)
        .collect()
}

/// Variants a recording never carries, and why: the tap leaves them out and the
/// writer refuses them as unmirrored rather than writing a row a replay could
/// not honour.
const NOT_RECORDED: &[(&str, &str, &str)] = &[
    (
        "WindowObservation",
        "Display",
        "its DisplayId names a display of the recording host's platform instance (ADR-0236 §3)",
    ),
    (
        "WindowObservation",
        "State",
        "it carries nothing: the owner reads the recording host's live window, and the tap \
         records the move it caused instead",
    ),
];

/// A sample of each variant in [`NOT_RECORDED`].
fn unrecorded_sample(enumeration: &str, variant: &str) -> Option<InputRecord> {
    match (enumeration, variant) {
        ("WindowObservation", "Display") => {
            let display = flui_platform::DisplayRegistry::new()
                .mint(&flui_platform::DisplayKey::Injected(1))
                .expect("display id");
            Some(window(WindowObservation::Display(
                flui_runtime::owner::DisplayUpdate::new(Some(flui_platform::WindowDisplay::new(
                    display, None,
                ))),
            )))
        }
        ("WindowObservation", "State") => Some(window(WindowObservation::State)),
        _ => None,
    }
}

#[test]
fn every_vocabulary_variant_round_trips_through_the_recording_dto() {
    let mut missing = Vec::new();
    let mut changed = Vec::new();
    for &(enumeration, variant) in generated::VARIANTS {
        if let Some(&(.., why)) = NOT_RECORDED
            .iter()
            .find(|&&(e, v, _)| (e, v) == (enumeration, variant))
        {
            let record = unrecorded_sample(enumeration, variant)
                .unwrap_or_else(|| panic!("{enumeration}::{variant} has no sample"));
            let mut writer = RecordingWriter::try_new(
                Vec::new(),
                &RecordingHeader::new(RecordingClock::Monotonic),
            )
            .expect("header");
            assert!(
                writer.write(&record).is_err(),
                "{enumeration}::{variant} is not recorded ({why}), so the writer refuses it"
            );
            continue;
        }
        let Some(records) = sample(enumeration, variant) else {
            missing.push(format!("{enumeration}::{variant}"));
            continue;
        };
        let written = format!("{records:?}");
        assert!(
            written.contains(variant),
            "the sample for {enumeration}::{variant} does not carry it: {written}"
        );
        let read = format!("{:?}", round_trip(&records));
        if read != written {
            changed.push(format!(
                "{enumeration}::{variant}\n  wrote {written}\n  read  {read}"
            ));
        }
    }
    assert!(
        missing.is_empty(),
        "variants without a sample (mirror them in the recording DTO, then add one here): {missing:#?}"
    );
    assert!(
        changed.is_empty(),
        "variants the DTO changed:\n{}",
        changed.join("\n")
    );
}

/// A recorded floating keyboard names no inset, since it covers no edge: a
/// row that names both is refused, not read as either.
#[test]
fn a_floating_keyboard_recorded_with_an_inset_is_refused() {
    let floating = window(WindowObservation::Insets(
        WindowInsets::ZERO.with_keyboard(
            SoftKeyboard::try_at_rest(KeyboardPlacement::Floating {
                frame: Rect::from_ltrb(40.0, 300.0, 360.0, 560.0),
            })
            .expect("a valid keyboard"),
        ),
    ));
    let mut writer =
        RecordingWriter::try_new(Vec::new(), &RecordingHeader::new(RecordingClock::Monotonic))
            .expect("header");
    writer.write(&floating).expect("row");
    let written = String::from_utf8(writer.finish().expect("flush")).expect("JSON Lines are UTF-8");
    let read = |recording: &str| {
        RecordingReader::try_new(recording.as_bytes())
            .expect("header")
            .map(|row| row.map(|row| row.record))
            .collect::<Result<Vec<InputRecord>, _>>()
    };
    assert_eq!(
        format!("{:?}", read(&written).expect("the row reads back")),
        format!("{:?}", [floating])
    );
    let at_rest = r#""target":[0.0,0.0,0.0,0.0],"floating""#;
    assert!(written.contains(at_rest), "{written}");
    let contradictory = written.replacen(at_rest, r#""target":[0.0,0.0,336.0,0.0],"floating""#, 1);
    assert!(read(&contradictory).is_err());
}

/// The JSON a preferences row is written as, field for field: the row's schema
/// is shared with the native recording's (`flui-protocol`), and sharing it must
/// not change a byte of recordings already written.
#[test]
fn preference_rows_keep_their_json_spelling() {
    let rows = [
        preferences(full_preferences()),
        preferences(
            SystemPreferences::default()
                .with_motion(MotionPreference::from_duration_scale(0.5).expect("finite"))
                .with_text_weight(TextWeightPreference::from_adjustment(-100))
                .with_wheel(WheelPreferences::default().with_vertical(WheelStep::Page)),
        ),
        preferences(SystemPreferences::default()),
    ];
    let mut writer =
        RecordingWriter::try_new(Vec::new(), &RecordingHeader::new(RecordingClock::Monotonic))
            .expect("header");
    for row in &rows {
        writer.write(row).expect("row");
    }
    let bytes = writer.finish().expect("flush");
    let text = String::from_utf8(bytes).expect("JSON Lines are UTF-8");
    let written: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(
        written,
        [
            concat!(
                r#"{"preferences":{"revision":7,"text_scale":1.25,"motion":"reduce","#,
                r#""high_contrast":true,"haptics":false,"energy_saver":true,"text_weight":"bold","#,
                r#""text_smoothing":{"subpixel":{"order":"bgr"}},"#,
                r#""locales":["en-US","ar-EG"],"#,
                r#""regional":{"first_weekday":"mon","hour_cycle":"h23","measurement":"metric","#,
                r#""numbering":"arab","region":"GB"},"#,
                r#""gestures":{"double_click_interval_ns":500000000,"#,
                r#""double_tap_interval_ns":300000000,"long_press_timeout_ns":450000000,"#,
                r#""native_mouse_geometry":{"double_click_area":[4,4],"drag_tolerance":[2,3],"#,
                r#""pixel_ratio":1.5},"native_touch_geometry":{"touch_slop":8,"#,
                r#""double_tap_slop":100,"min_fling":50,"max_fling":8000,"pixel_ratio":1.5}},"#,
                r#""wheel_vertical":{"lines":3},"wheel_horizontal_characters":2,"#,
                r#""accent_color":[0.0,0.47058824,0.84313726,1.0],"#,
                r#""scroll_bar_visibility":"always","scroll_track_click":"jump_to_spot"}}"#,
            ),
            concat!(
                r#"{"preferences":{"revision":7,"motion":{"scaled":0.5},"#,
                r#""text_weight":{"adjustment":-100},"gestures":{},"wheel_vertical":"page"}}"#,
            ),
            r#"{"preferences":{"revision":7,"gestures":{}}}"#,
        ]
    );
}

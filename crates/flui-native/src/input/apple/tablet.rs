//! AppKit tablet proximity and pen-point readings, kept pure so unit tests
//! run on every host.

#![forbid(unsafe_code)]

use flui_platform::input::pointer::PenTool;

use crate::input::assembly::{PenAngles, RawSensors};

/// The AppKit `NSPointingDeviceType` values that carry stylus state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointingDeviceKind {
    /// `NSPointingDeviceType::Pen` (stylus tip).
    Pen,
    /// `NSPointingDeviceType::Eraser` (stylus tail).
    Eraser,
    /// Cursor puck or unknown pointing device.
    Other,
}

/// What a `TabletProximity` event changed for the active stylus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProximityChange {
    /// A stylus entered proximity with this tool.
    Entered(PenTool),
    /// The previously active stylus left proximity.
    Left(PenTool),
    /// No stylus state changed.
    Unchanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActivePen {
    device_id: usize,
    tool: PenTool,
}

/// Tracks which stylus tool is currently in tablet proximity on macOS.
#[derive(Debug, Default)]
pub(crate) struct TabletState {
    active: Option<ActivePen>,
}

impl TabletState {
    /// Record an AppKit proximity event (`isEnteringProximity`,
    /// `pointingDeviceID`, `pointingDeviceType`).
    pub(crate) fn proximity(
        &mut self,
        entering: bool,
        device_id: usize,
        kind: PointingDeviceKind,
    ) -> ProximityChange {
        let tool = match kind {
            PointingDeviceKind::Pen => Some(PenTool::Tip),
            PointingDeviceKind::Eraser => Some(PenTool::Eraser),
            PointingDeviceKind::Other => None,
        };
        if entering {
            if let Some(tool) = tool {
                self.active = Some(ActivePen { device_id, tool });
                return ProximityChange::Entered(tool);
            }
            if let Some(prev) = self.active.take() {
                return ProximityChange::Left(prev.tool);
            }
            return ProximityChange::Unchanged;
        }
        if let Some(prev) = self.active
            && (prev.device_id == device_id || device_id == 0)
        {
            self.active = None;
            return ProximityChange::Left(prev.tool);
        }
        ProximityChange::Unchanged
    }

    /// The active stylus tool in proximity, if any.
    pub(crate) fn active_tool(&self) -> Option<PenTool> {
        self.active.map(|pen| pen.tool)
    }
}

/// Convert AppKit tablet sensor readings into the shared [`RawSensors`].
///
/// AppKit reports `tilt` in `[-1.0, 1.0]` along each axis (corresponding to
/// `[-90, 90]` degrees), `pressure` in `[0.0, 1.0]`, `tangentialPressure`
/// in `[-1.0, 1.0]`, and `rotation` in degrees. Non-finite values are
/// dropped.
pub(crate) fn sensors(
    pressure: f32,
    tangential_pressure: f32,
    tilt_x: f64,
    tilt_y: f64,
    rotation_degrees: f32,
) -> RawSensors {
    let angles = (tilt_x.is_finite() && tilt_y.is_finite()).then(|| PenAngles::TiltDegrees {
        x: tilt_x.clamp(-1.0, 1.0) * 90.0,
        // AppKit `tilt.y` is Y-up (+1.0 toward top of screen); FLUI tilt is Y-down.
        y: -tilt_y.clamp(-1.0, 1.0) * 90.0,
    });
    RawSensors {
        pressure: pressure.is_finite().then(|| f64::from(pressure)),
        tangential_pressure: tangential_pressure
            .is_finite()
            .then(|| f64::from(tangential_pressure)),
        angles,
        twist_degrees: rotation_degrees
            .is_finite()
            .then(|| f64::from(rotation_degrees)),
        hover_distance: None,
        contact_size: None,
    }
    .normalize_driver_readings()
}

#[cfg(test)]
mod tests {
    use flui_platform::input::pointer::PenTool;

    use super::{PointingDeviceKind, ProximityChange, TabletState, sensors};
    use crate::input::assembly::PenAngles;

    #[test]
    fn tablet_proximity_tracks_tip_and_eraser_transitions() {
        let mut state = TabletState::default();
        assert_eq!(state.active_tool(), None);

        assert_eq!(
            state.proximity(true, 42, PointingDeviceKind::Pen),
            ProximityChange::Entered(PenTool::Tip)
        );
        assert_eq!(state.active_tool(), Some(PenTool::Tip));

        // Leaving with a different device id does not clear the active pen.
        assert_eq!(
            state.proximity(false, 99, PointingDeviceKind::Pen),
            ProximityChange::Unchanged
        );
        assert_eq!(state.active_tool(), Some(PenTool::Tip));

        // Flipping to the eraser updates the active tool.
        assert_eq!(
            state.proximity(true, 43, PointingDeviceKind::Eraser),
            ProximityChange::Entered(PenTool::Eraser)
        );
        assert_eq!(state.active_tool(), Some(PenTool::Eraser));

        assert_eq!(
            state.proximity(false, 43, PointingDeviceKind::Eraser),
            ProximityChange::Left(PenTool::Eraser)
        );
        assert_eq!(state.active_tool(), None);

        // Entering with a non-pen pointing device clears an active pen.
        assert_eq!(
            state.proximity(true, 44, PointingDeviceKind::Pen),
            ProximityChange::Entered(PenTool::Tip)
        );
        assert_eq!(
            state.proximity(true, 45, PointingDeviceKind::Other),
            ProximityChange::Left(PenTool::Tip)
        );
        assert_eq!(state.active_tool(), None);
    }

    #[test]
    fn tablet_sensors_map_tilt_pressure_and_twist_and_drop_non_finite() {
        let s = sensors(0.75, -0.25, 0.5, -0.5, 180.0);
        assert_eq!(s.pressure, Some(0.75));
        assert_eq!(s.tangential_pressure, Some(-0.25));
        // AppKit tilt.y is Y-up (-0.5 toward user); FLUI tilt.y is Y-down (+45 deg).
        assert_eq!(s.angles, Some(PenAngles::TiltDegrees { x: 45.0, y: 45.0 }));
        assert_eq!(s.twist_degrees, Some(180.0));

        let bad = sensors(f32::NAN, f32::INFINITY, f64::NAN, 0.0, f32::NEG_INFINITY);
        assert_eq!(bad.pressure, None);
        assert_eq!(bad.tangential_pressure, None);
        assert_eq!(bad.angles, None);
        assert_eq!(bad.twist_degrees, None);
    }
}

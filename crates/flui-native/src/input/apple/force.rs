//! A Force Touch trackpad's pressure across one click. AppKit reports it
//! only on `NSEventTypePressure` events, between the press and the
//! release, while the drags between them carry none; and a force click
//! starts a second stage whose normalized curve begins again at zero.
//! The click's pressure is the first stage's latest reading, carried
//! onto the drags and held full through the second stage.

#![forbid(unsafe_code)]

/// The pressure of the click in progress.
#[derive(Debug, Default)]
pub(crate) struct ForceClick {
    pressure: Option<f64>,
}

impl ForceClick {
    /// A press or release: the next click starts unread.
    pub(crate) fn reset(&mut self) {
        self.pressure = None;
    }

    /// The click's pressure after a pressure event at `stage` reading
    /// `pressure`. A first-stage reading outside `0..=1` is no reading
    /// and keeps the last one; stage 0 means the trackpad no longer reads
    /// a click.
    pub(crate) fn pressure_event(&mut self, stage: isize, pressure: f32) -> Option<f64> {
        match stage {
            0 => self.pressure = None,
            1 => {
                let pressure = f64::from(pressure);
                if (0.0..=1.0).contains(&pressure) {
                    self.pressure = Some(pressure);
                }
            }
            _ => self.pressure = Some(1.0),
        }
        self.pressure
    }

    /// The pressure a drag within the click carries.
    pub(crate) fn drag(&self) -> Option<f64> {
        self.pressure
    }
}

#[cfg(test)]
mod tests {
    use super::ForceClick;

    #[test]
    fn a_force_click_keeps_its_pressure_across_drags_and_stages() {
        let mut click = ForceClick::default();
        assert_eq!(click.drag(), None, "an unread click");
        assert_eq!(click.pressure_event(1, 0.25), Some(0.25));
        assert_eq!(click.drag(), Some(0.25), "a drag carries the reading");
        assert_eq!(click.pressure_event(1, f32::NAN), Some(0.25), "no reading");
        assert_eq!(click.pressure_event(1, 0.75), Some(0.75));
        assert_eq!(
            click.pressure_event(2, 0.0),
            Some(1.0),
            "the second stage holds the first full"
        );
        assert_eq!(click.drag(), Some(1.0));
        assert_eq!(click.pressure_event(1, 0.5), Some(0.5), "back to the first");
        assert_eq!(click.pressure_event(0, 0.0), None, "no click read");
        click.pressure_event(1, 0.5);
        click.reset();
        assert_eq!(click.drag(), None, "the next click starts unread");
    }
}

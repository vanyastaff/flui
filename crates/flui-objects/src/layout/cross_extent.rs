//! What a line of boxes takes across it: a row of a flex or of a table, some of whose boxes may
//! stand on a shared baseline. The layout and the queries before it add the boxes up here, so a
//! height that is asked is the height laid out.

/// The extent across a line of the boxes taken in: the largest of them, or the reach of those on
/// the shared baseline above it and below it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CrossExtent {
    largest: f64,
    /// The greatest ascent and the greatest descent, once a box stands on the baseline.
    around_line: Option<(f64, f64)>,
}

impl CrossExtent {
    /// Takes in a box `cross` long, `baseline` from its start where it is aligned on one.
    pub(super) fn take(&mut self, cross: f64, baseline: Option<f64>) {
        self.largest = self.largest.max(cross);
        if let Some(ascent) = baseline {
            let descent = cross - ascent;
            self.around_line = Some(
                self.around_line
                    .map_or((ascent, descent), |(above, below)| {
                        (above.max(ascent), below.max(descent))
                    }),
            );
        }
    }

    /// How far down the shared baseline is, once a box stands on it.
    pub(super) fn baseline(self) -> Option<f64> {
        self.around_line.map(|(above, _)| above)
    }

    pub(super) fn extent(self) -> f64 {
        self.around_line.map_or(self.largest, |(above, below)| {
            self.largest.max(above + below)
        })
    }
}

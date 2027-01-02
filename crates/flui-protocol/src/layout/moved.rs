//! `window.layout_shifts`: what moved in a window since an earlier layout of it (ADR-0589 §5).

use std::fmt;

use super::LayoutShifts;
use crate::tree::WindowId;

/// `window.layout_shifts`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LayoutShiftsParams {
    /// The window.
    pub window: WindowId,
    /// An earlier layout, as an answer named it: `l3`. Left out: the one from before the last reload,
    /// or the last answer's.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub from: Option<String>,
}

impl LayoutShiftsParams {
    /// What moved in `window` since the last reload, or the last answer.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self { window, from: None }
    }

    /// What moved since the layout `from`.
    #[must_use]
    pub fn from(mut self, from: impl Into<String>) -> Self {
        self.from = Some(from.into());
        self
    }
}

/// What moved in a window. Its `Display` is what a model reads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LayoutShiftsReading {
    /// What the layout of now is kept as, for a later call to name.
    pub layout: String,
    /// What it was compared with. None where no layout of the window was kept.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub from: Option<String>,
    /// With nothing compared, the last layout kept of the window: one from before an earlier reload, which
    /// `from` may name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub earlier: Option<String>,
    /// Whether the layout compared with is the one from before the last reload. With no `from`, that none
    /// of the window was read then.
    pub since_reload: bool,
    /// Whether the app was started anew between the two: it may show another screen.
    pub restarted: bool,
    /// Whether both were read once the window had settled; an animation may be what moved something
    /// otherwise.
    pub settled: bool,
    /// What differs. None where nothing does.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub shifts: Option<LayoutShifts>,
}

impl LayoutShiftsReading {
    /// A reading that was kept as `layout`, once the window had settled, with nothing to compare with.
    #[must_use]
    pub fn new(layout: impl Into<String>) -> Self {
        Self {
            layout: layout.into(),
            from: None,
            earlier: None,
            since_reload: false,
            restarted: false,
            settled: true,
            shifts: None,
        }
    }
}

impl fmt::Display for LayoutShiftsReading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let layout = &self.layout;
        match &self.from {
            None if self.since_reload => {
                f.write_str(
                    "the window was not read before the last reload, so nothing is compared",
                )?;
                if let Some(earlier) = &self.earlier {
                    write!(
                        f,
                        "; {earlier} is from before that: ask with it as `from` for all that moved since"
                    )?;
                }
                write!(f, "; now kept as {layout}")?;
            }
            None => write!(
                f,
                "kept as {layout}, the first of this window: make the change, then ask with it as `from`"
            )?,
            Some(from) => {
                match &self.shifts {
                    Some(shifts) => write!(f, "{shifts}")?,
                    None => f.write_str(
                        "nothing moved: each element has the box, the role and the name it had",
                    )?,
                }
                let when = if self.since_reload {
                    ", from before the last reload"
                } else {
                    ""
                };
                write!(f, "\nsince {from}{when}; kept as {layout}")?;
            }
        }
        if self.restarted && self.shifts.is_some() {
            f.write_str(
                "\nthe app was started anew between the two: where it shows another screen than the one that \
                 was edited, go back to that and ask again",
            )?;
        }
        if !self.settled {
            f.write_str("\nthe window had not settled: an animation may have moved some of it")?;
        }
        Ok(())
    }
}

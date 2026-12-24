//! Which of a simulator's displays shows the app's window.
//!
//! A foldable iPhone has two displays of its own, and `simctl io screenshot` with no `--display`
//! captures the inner one, black while the device is folded. `simctl io enumerate` lists the
//! displays ([`parse_displays`]) and reports both as on, so the window's size is what tells them
//! apart ([`showing`]).

use flui_protocol::session::Placement;

use super::screenshot::SIZE_TOLERANCE;

/// The most displays of its own the lane reads of one simulator.
const MAX_DISPLAYS: usize = 16;

/// A display the simulated device has of its own, not one that would be attached to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Display {
    /// The number `simctl io --display` takes.
    pub id: u32,
    /// Its pixels in the device's upright position, width then height.
    pub pixels: (u32, u32),
}

/// The displays of its own in what `simctl io <udid> enumerate` printed; an entry the lane cannot
/// read is left out.
///
/// ```
/// use flui_driver::lane::ios_simulator::display::parse_displays;
///
/// let listed = "Connected Screens:
///     (1) LCD:
///         Screen ID: 1
///         Screen Type: Integrated
///         Pixel Size: {1398, 2034}
///     (2) TVOut:
///         Screen ID: 2
///         Screen Type: TVOut
///         Pixel Size: {720, 480}";
/// let displays = parse_displays(listed);
/// assert_eq!(displays.len(), 1);
/// assert_eq!((displays[0].id, displays[0].pixels), (1, (1398, 2034)));
/// ```
#[must_use]
pub fn parse_displays(listed: &str) -> Vec<Display> {
    let mut displays = Vec::new();
    // The entry being read: its number, and whether it is a display of the device itself.
    let (mut id, mut own) = (None, false);
    for line in listed.lines() {
        let Some((key, value)) = line.trim().split_once(": ") else {
            continue;
        };
        match key {
            "Screen ID" => (id, own) = (value.parse().ok(), false),
            "Screen Type" => own = value == "Integrated",
            "Pixel Size" if own => {
                if let (Some(id), Some(pixels)) = (id.take(), size(value)) {
                    displays.push(Display { id, pixels });
                }
            }
            _ => {}
        }
        if displays.len() == MAX_DISPLAYS {
            break;
        }
    }
    displays
}

/// The size `{1398, 2034}` spells.
fn size(value: &str) -> Option<(u32, u32)> {
    let (width, height) = value
        .strip_prefix('{')?
        .strip_suffix('}')?
        .split_once(", ")?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// The display the window `placement` describes fills, upright or turned a quarter. `None` leaves
/// the choice to `simctl`: for a device with one display, and when no display or more than one has
/// the window's size.
#[must_use]
pub fn showing(displays: &[Display], placement: &Placement) -> Option<u32> {
    if displays.len() < 2 {
        return None;
    }
    let (width, height) = (
        placement.size.width * placement.scale,
        placement.size.height * placement.scale,
    );
    let near = |side: u32, logical: f64| (f64::from(side) - logical).abs() <= SIZE_TOLERANCE;
    let mut filled = displays.iter().filter(|display| {
        let (across, down) = display.pixels;
        (near(across, width) && near(down, height)) || (near(across, height) && near(down, width))
    });
    let display = filled.next()?;
    filled.next().is_none().then_some(display.id)
}

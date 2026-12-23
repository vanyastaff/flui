//! Two windows — a second window opened beside the first, each with its own
//! UI runtime, both drawn by the application's one raster executor
//! (ADR-0305). Each window counts its own presses, and its other button
//! opens one more window through the `Windows` capability (ADR-0446).
//!
//! It is what the runs of the threaded placement use (ADR-0305 §10): on
//! Wayland and Windows the raster thread draws every window, and on X11 and
//! macOS the owner thread does until a run there makes them threaded.
//!
//! Run with: cargo run --example two_windows --features images

use flui::app::{AppConfig, decode_window_icon};
use flui::prelude::*;
use flui::view::{NewWindow, Windows};
use flui::widgets::SafeArea;

#[derive(Clone, StatefulView)]
struct WindowView;

struct WindowState {
    presses: Signal<usize>,
    /// Why the last open failed, shown under the buttons.
    status: Signal<String>,
    /// `None` on a host that opens no second window: a phone or a browser
    /// tab.
    windows: Option<Windows>,
}

impl StatefulView for WindowView {
    type State = WindowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WindowState {
            presses: ctx.signal(0),
            status: ctx.signal(String::new()),
            windows: ctx.windows(),
        }
    }
}

impl ViewState<WindowView> for WindowState {
    fn build(&self, _view: &WindowView, ctx: &dyn BuildContext) -> impl IntoView {
        let presses = self.presses;
        let status = self.status;
        let windows = self.windows.clone();
        SafeArea::new(
            Center::new().child(
                Column::new((
                    Text::new(format!("Pressed {} times", presses.get(ctx))),
                    SizedBox::height(16.0),
                    RawButton::new(Text::new("Press"))
                        .on_pressed(move |ctx| presses.update(ctx, |n| *n += 1)),
                    SizedBox::height(16.0),
                    RawButton::new(Text::new("Open another window"))
                        .on_pressed(move |ctx| status.set(ctx, open_another(windows.as_ref()))),
                    Text::new(status.get(ctx)),
                ))
                .main_axis_alignment(MainAxisAlignment::Center),
            ),
        )
    }
}

/// Open one more window beside this one, and answer why it did not open.
///
/// The window is detached: it stays open until its own close, not until this
/// window's state goes.
fn open_another(windows: Option<&Windows>) -> String {
    let Some(windows) = windows else {
        return String::from("This system has one window.");
    };
    match windows.open(NewWindow::new().title("Another window"), WindowView) {
        Ok(opened) => {
            opened.detach();
            String::new()
        }
        Err(error) => error.to_string(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let icon = decode_window_icon(include_bytes!("../assets/brand/flui.ico"))?;
    Application::new()
        .config(AppConfig::new().title("Two windows").icon(icon))
        .run(WindowView)?;
    Ok(())
}

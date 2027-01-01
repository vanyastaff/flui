//! Runs a FLUI interface inside an application that has a loop of its own: a game engine, a CAD
//! viewport, a video player (ADR-0554).
//!
//! [`EmbeddedUi`] is the interface. The application gives it input, calls
//! [`turn`](EmbeddedUi::turn) with the time it is, and gets back a frame to draw, if the picture
//! changed, and when to call again. FLUI never calls the application, except the
//! [wake](EmbedOptions::on_wake) it was given, which only schedules.
//!
//! ```
//! use flui_embed::{EmbedOptions, EmbeddedUi, NextTurn};
//! use flui_foundation::geometry::{DevicePixelRatio, Size};
//! use flui_widgets::SizedBox;
//! use web_time::Instant;
//!
//! let scale = DevicePixelRatio::try_new(2.0).expect("a screen's scale");
//! let options = EmbedOptions::new(Size::new(1280, 720), scale, Instant::now());
//! let mut ui = EmbeddedUi::try_new(options, SizedBox::shrink())?;
//!
//! // Once in each iteration of the application's loop:
//! let turn = ui.turn(Instant::now());
//! if let Some(frame) = turn.frame {
//!     // The picture changed. Dropped here, the frame is offered again by the next turn.
//!     drop(frame);
//! }
//! match turn.next {
//!     NextTurn::Now => { /* call `turn` in the next iteration */ }
//!     NextTurn::At(_when) => { /* or sleep until then */ }
//!     NextTurn::WhenWoken => { /* or until there is input, or the wake */ }
//! }
//! # Ok::<(), flui_embed::EmbedError>(())
//! ```
//!
//! # Time
//!
//! The application's time is the only time the interface has: its animations, gestures and timers
//! read the last `now` a turn was given. An application that passes the time of its simulation
//! pauses, slows and replays its interface with it.
//!
//! # A loop that sleeps
//!
//! An application that draws all the time calls `turn` in every iteration and may ignore
//! [`Turn::next`]. One that sleeps does so until `next`, its own events or the wake. After it
//! gives the interface input or a new size it calls `turn` without waiting: what `next` answered
//! was computed before.
//!
//! An application that has nothing to draw on for a while (its window is covered, a loading screen
//! is up) says so with [`EmbeddedUi::set_visible`]. One that only drops the frames, and turns at
//! once on the wake each drop brings, runs without a pause for as long as it does.
//!
//! # Drawing
//!
//! With the feature `wgpu-31`, `EmbeddedPainter` draws the frames on the application's own
//! `wgpu` device, into a texture it keeps: a small change redraws its part alone, and an interface
//! at rest draws nothing. The application lays the texture over what it drew
//! (`EmbeddedPainter::composite`), or samples it where it likes, on a face of a model for one.
//!
//! The device's two handlers stay the application's. It installs them through `DeviceWatch`, so
//! that the painter hears of its own errors and of a loss:
//!
#![cfg_attr(feature = "wgpu-31", doc = "```no_run")]
#![cfg_attr(not(feature = "wgpu-31"), doc = "```ignore")]
//! # use flui_embed::EmbeddedUi;
//! use flui_embed::{DeviceWatch, EmbeddedPainter, HostDevice, PaintError, wgpu};
//!
//! # fn run(
//! #     mut ui: EmbeddedUi,
//! #     (instance, adapter, device, queue): (wgpu::Instance, wgpu::Adapter, wgpu::Device, wgpu::Queue),
//! #     view: wgpu::TextureView,
//! #     format: wgpu::TextureFormat,
//! # ) -> Result<(), PaintError> {
//! let watch = DeviceWatch::install(
//!     &device,
//!     |error| eprintln!("an error of the application's: {error}"),
//!     |reason, message| eprintln!("the device is lost: {reason:?} {message}"),
//! );
//! let lent = HostDevice::new(instance, adapter, device.clone(), queue.clone(), watch);
//! let mut painter = EmbeddedPainter::try_new(ui.link(), lent, format)?;
//!
//! // Once in each iteration, after the application drew its own scene into `view`:
//! let turn = ui.turn(web_time::Instant::now());
//! if let Some(frame) = turn.frame {
//!     match painter.draw(frame) {
//!         Ok(_drawn) => {}
//!         Err(PaintError::DeviceLost) => { /* make another, and `replace_device` */ }
//!         // The interface offers the picture again.
//!         Err(error) => eprintln!("the interface was not drawn: {error}"),
//!     }
//! }
//! let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
//! painter.composite(&mut encoder, &view, format);
//! queue.submit([encoder.finish()]);
//! # Ok(())
//! # }
//! ```

#![deny(missing_docs)]

mod frame;
mod landing;
mod options;
#[cfg(feature = "wgpu-31")]
mod painter;
#[cfg(feature = "testing")]
pub mod testing;
mod turn;
mod ui;
mod wake;
mod window;

#[cfg(feature = "wgpu-31")]
pub use flui_engine::{
    Error as EngineError,
    device::{DeviceWatch, HostDevice, LimitReduction},
    wgpu,
};
pub use frame::EmbeddedFrame;
pub use options::EmbedOptions;
#[cfg(feature = "wgpu-31")]
pub use painter::{DrawOutcome, EmbeddedPainter, PaintError, PaintLink};
pub use turn::{NextTurn, Turn};
pub use ui::{EmbedError, EmbeddedUi, InputHandled};
pub use window::TextInputTarget;

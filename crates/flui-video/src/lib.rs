//! The system's player of videos behind `Video` and `VideoView` of `flui-widgets` (ADR-0604 §8).
//!
//! An application that shows a video registers [`VideoPlugin`]. What a video is asked for, how long
//! it keeps a player and what the application reads of it is `flui_platform::video`, the same on
//! every system; a player here does as it is ordered, and reports.
//!
//! | System | The player |
//! |---|---|
//! | the Web | a `<video>` element, with the formats of the browser. It plays a film that is heard only once the user has pressed something ([`Hold::NeedsPress`]), and no file of the device. [`Heard::Mixed`] changes nothing |
//! | the others | none yet: a video there is [`VideoEngineState::Refused`] with `NotYetOnThisHost`, and its widget shows the placeholder |
//!
//! [`Heard::Mixed`]: flui_platform::video::Heard::Mixed
//! [`Hold::NeedsPress`]: flui_platform::video::Hold::NeedsPress
//! [`VideoEngineState::Refused`]: flui_platform::video::VideoEngineState::Refused

#[cfg(target_arch = "wasm32")]
mod web;

use flui_platform::Unsupported;
#[cfg(not(target_arch = "wasm32"))]
use flui_platform::UnsupportedReason;
use flui_platform::capability::{CapabilityRegistrar, Plugin, ProviderContext};
use flui_platform::video::{VideoCapability, Videos};

/// The provider of videos for the system the application runs on.
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoPlugin {
    keeps: Option<usize>,
}

impl VideoPlugin {
    /// The plugin for the current system.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many of the videos that nobody sees keep their player, those seen last: the others load
    /// anew as they are seen again. [`Videos::keeps`] says how many without it.
    #[must_use]
    pub const fn keeps(mut self, videos: usize) -> Self {
        self.keeps = Some(videos);
        self
    }
}

impl Plugin for VideoPlugin {
    fn register(&self, registrar: &mut CapabilityRegistrar) {
        let keeps = self.keeps;
        registrar.provide::<VideoCapability>(move |ctx: &ProviderContext<'_>| {
            let videos = videos(ctx)?;
            Ok(match keeps {
                Some(keeps) => videos.keeps(keeps),
                None => videos,
            })
        });
    }
}

#[cfg(target_arch = "wasm32")]
#[expect(clippy::unnecessary_wraps, reason = "the other systems refuse")]
fn videos(ctx: &ProviderContext<'_>) -> Result<Videos, Unsupported> {
    Ok(Videos::new(web::Elements, ctx.completions().clone()))
}

#[cfg(not(target_arch = "wasm32"))]
fn videos(_ctx: &ProviderContext<'_>) -> Result<Videos, Unsupported> {
    let why = UnsupportedReason::NotYetOnThisHost;
    Err(Unsupported::of::<VideoCapability>(why))
}

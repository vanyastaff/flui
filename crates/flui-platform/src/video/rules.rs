//! What an application asks of a video.

use std::path::PathBuf;
use std::rc::Rc;

use crate::http::HttpUrl;

/// Where a video comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VideoSource {
    /// A film or a stream at an address: what the system's player loads by itself.
    Address(HttpUrl),
    /// A file on this device.
    File(Rc<PathBuf>),
}

impl VideoSource {
    /// The film or the stream at `address`.
    #[must_use]
    pub const fn address(address: HttpUrl) -> Self {
        Self::Address(address)
    }

    /// The film in the file at `path`. A browser has no files, and does not play it.
    #[must_use]
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self::File(Rc::new(path.into()))
    }
}

/// What the sound of a video does to the sound of other applications.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "it stops it or it does not")]
pub enum AudioMixing {
    /// It stops what they play, as a film does.
    #[default]
    Alone,
    /// It is heard beside it, as a sound of a game is.
    Mixed,
}

/// How a video is played, given with it and never changed.
///
/// A new one says that the video waits for [`play`](super::HeldVideo::play), ends once, is heard
/// alone and stands still while nobody sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VideoRules {
    plays_at_once: bool,
    goes_round: bool,
    is_muted: bool,
    mixing: AudioMixing,
    plays_unseen: bool,
}

impl VideoRules {
    /// The rules of a film the user starts.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// It plays as soon as it is seen. A browser does so for a [muted](Self::muted) one, and may
    /// want a press for another ([`Hold::NeedsPress`](super::Hold::NeedsPress)).
    #[must_use]
    pub const fn plays_at_once(mut self) -> Self {
        self.plays_at_once = true;
        self
    }

    /// It begins again at its end, without a gap where the engine can.
    #[must_use]
    pub const fn goes_round(mut self) -> Self {
        self.goes_round = true;
        self
    }

    /// It is silent until the application says otherwise. A silent one leaves the sound of others
    /// alone, whatever [`heard`](Self::heard) says.
    #[must_use]
    pub const fn muted(mut self) -> Self {
        self.is_muted = true;
        self
    }

    /// What its sound does to that of other applications.
    #[must_use]
    pub const fn heard(mut self, mixing: AudioMixing) -> Self {
        self.mixing = mixing;
        self
    }

    /// It goes on while nobody sees it: what is listened to.
    #[must_use]
    pub const fn plays_unseen(mut self) -> Self {
        self.plays_unseen = true;
        self
    }

    pub(super) const fn does_play_at_once(self) -> bool {
        self.plays_at_once
    }

    pub(super) const fn does_go_round(self) -> bool {
        self.goes_round
    }

    pub(super) const fn is_muted(self) -> bool {
        self.is_muted
    }

    pub(super) const fn does_play_unseen(self) -> bool {
        self.plays_unseen
    }

    pub(super) const fn sound(self) -> AudioMixing {
        self.mixing
    }
}

/// How loud a video is, from silence to the whole of its own sound.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Volume(f64);

impl Volume {
    /// The whole of it.
    pub const FULL: Self = Self(1.0);

    /// `share` of the whole, between 0 and 1; past either it is that end. Nothing for no number.
    #[must_use]
    pub const fn try_new(share: f64) -> Option<Self> {
        if share.is_nan() {
            return None;
        }
        Some(Self(share.clamp(0.0, 1.0)))
    }

    /// The share, between 0 and 1.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl Default for Volume {
    fn default() -> Self {
        Self::FULL
    }
}

/// How fast a video plays: 1 is its own time.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Speed(f64);

impl Speed {
    /// Its own time.
    pub const OWN: Self = Self(1.0);
    /// The slowest there is: a slower one stands still on some engine.
    pub const SLOWEST: Self = Self(0.25);
    /// The fastest there is.
    pub const FASTEST: Self = Self(4.0);

    /// `times` its own time, between [`SLOWEST`](Self::SLOWEST) and [`FASTEST`](Self::FASTEST);
    /// past either it is that end. Nothing for no number. An engine that cannot go so fast goes as
    /// fast as it can, and [`Position::speed`](super::Position::speed) says how fast that is.
    #[must_use]
    pub const fn try_new(times: f64) -> Option<Self> {
        if times.is_nan() {
            return None;
        }
        Some(Self(times.clamp(Self::SLOWEST.0, Self::FASTEST.0)))
    }

    /// How many times its own time.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl Default for Speed {
    fn default() -> Self {
        Self::OWN
    }
}

/// How near a seek comes to the place it is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an engine that leaves one out does not compile"
)]
pub enum SeekTo {
    /// To the picture at that place, however long it takes to find.
    Exact,
    /// To the nearest picture the engine can show at once: for a finger that is on its way.
    Near,
}

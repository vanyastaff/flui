//! How a Wayland window asks to be activated (`xdg-activation`): the token
//! it asks the compositor for, what that token names, and when the window
//! hands it back.
//!
//! A client cannot focus its own window on Wayland. It asks the compositor
//! for a token (`xdg_activation_v1.get_activation_token`), names on it the
//! user input the request comes from (its seat and serial) and the surface
//! that input went to, commits it, and once the token comes (`done`) hands it
//! back with the surface to activate (`xdg_activation_v1.activate`). The
//! compositor decides from the token whether the window takes the focus: a
//! token that names a recent input of a focused surface may, one that names
//! no input asks for the user's attention instead (most compositors mark the
//! window urgent). So the window never takes the focus from another
//! application on its own, and its capability says `Emulated`.
//!
//! A token the launcher handed the process (`XDG_ACTIVATION_TOKEN`) is used
//! the same way, by the first window the process holds.
//!
//! A surface not mapped yet cannot be activated, so a token waits until the
//! compositor has shown the window once.

#![forbid(unsafe_code)]

use crate::owner::linux::wayland::activation::ActivationToken;
use crate::owner::linux::wayland::user_input::UserInput;

/// A request on a token object, after `get_activation_token` made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TokenRequest<Seat, Surface> {
    /// `set_serial`: the input the activation comes from.
    SetSerial {
        /// Its serial.
        serial: u32,
        /// Its seat.
        seat: Seat,
    },
    /// `set_surface`: the surface that input went to.
    SetSurface(Surface),
    /// `commit`: the compositor answers with the token.
    Commit,
}

/// The requests that make a token for `input`, a user input whose seat still
/// exists, or for none, in the order the protocol takes them: what the token
/// names, then the commit. A surface that no longer exists (`surface_alive`)
/// is not named. A token that names no input asks the compositor for the
/// user's attention rather than the focus.
pub(crate) fn token_requests<Seat, Surface>(
    input: Option<UserInput<Seat, Surface>>,
    surface_alive: impl Fn(&Surface) -> bool,
) -> Vec<TokenRequest<Seat, Surface>> {
    let mut requests = Vec::with_capacity(3);
    if let Some(UserInput {
        seat,
        serial,
        surface,
    }) = input
    {
        requests.push(TokenRequest::SetSerial { serial, seat });
        if surface_alive(&surface) {
            requests.push(TokenRequest::SetSurface(surface));
        }
    }
    requests.push(TokenRequest::Commit);
    requests
}

/// What a window asked a token of its compositor for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenPurpose {
    /// To come forward (`WindowCommand::Activate`) with the input it names.
    Activation,
    /// To be marked: a token that names no input
    /// (`WindowCommand::RequestAttention`, or an activation without one). The
    /// window may take it back while it is on its way or waits here.
    Attention,
}

/// The tokens a window holds and has not handed back: those the compositor
/// answered its requests with and the one its launcher gave.
#[derive(Debug, Default)]
pub(crate) struct Tokens {
    /// Those the window comes forward with, in the order they came.
    held: Vec<ActivationToken>,
    /// The window asks for attention, and has not handed the compositor the
    /// token that says so.
    asks_attention: bool,
    /// The token of that request, once it came.
    attention: Option<ActivationToken>,
}

impl Tokens {
    /// A token came for the window to come forward with.
    pub(crate) fn grant(&mut self, token: ActivationToken) {
        self.held.push(token);
    }

    /// Whether the window holds a token to come forward with.
    #[cfg(any(wayland_host, test))]
    pub(crate) fn are_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// The compositor answered a request of `purpose` with `token`. One for
    /// an attention the window asks for no longer is dropped: the compositor
    /// marks a window by the token handed back, not by the one it gave.
    pub(crate) fn answered(&mut self, purpose: TokenPurpose, token: ActivationToken) {
        match purpose {
            TokenPurpose::Activation => self.grant(token),
            TokenPurpose::Attention if self.asks_attention => self.attention = Some(token),
            TokenPurpose::Attention => {}
        }
    }

    /// The window asks for attention, or no longer does. `true` where it
    /// needs a token for it: a request on its way serves every one made
    /// before it is handed back.
    pub(crate) fn ask_attention(&mut self, asks: bool) -> bool {
        self.attention = self.attention.take().filter(|_| asks);
        !std::mem::replace(&mut self.asks_attention, asks) && asks
    }

    /// The tokens the window hands back now, each once: every one held once
    /// the compositor has shown the window (`mapped`), none before. The one
    /// that asks for attention comes last, so a window that came forward with
    /// another is not marked.
    pub(crate) fn take_due(&mut self, mapped: bool) -> Vec<ActivationToken> {
        if !mapped {
            return Vec::new();
        }
        let mut due = std::mem::take(&mut self.held);
        if let Some(token) = self.attention.take() {
            self.asks_attention = false;
            due.push(token);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A seat by a name of the test's, and a surface, with whether it still
    /// exists.
    type Seat = &'static str;
    type Surface = (&'static str, bool);

    fn requests(input: Option<UserInput<Seat, Surface>>) -> Vec<TokenRequest<Seat, Surface>> {
        token_requests(input, |surface| surface.1)
    }

    fn token(name: &str) -> ActivationToken {
        ActivationToken::new(name.to_owned())
    }

    /// The token names the last input: its serial with its seat, then the
    /// surface it went to, and the commit comes last, as the protocol
    /// requires; without an input the token names nothing and asks for
    /// attention.
    #[test]
    fn a_token_names_the_last_input_before_its_commit() {
        let seat = "seat0";
        let surface = ("focused", true);
        assert_eq!(
            requests(Some(UserInput {
                seat,
                serial: 42,
                surface,
            })),
            vec![
                TokenRequest::SetSerial { serial: 42, seat },
                TokenRequest::SetSurface(surface),
                TokenRequest::Commit,
            ]
        );
        assert_eq!(requests(None), vec![TokenRequest::Commit], "no input");
    }

    /// A surface that closed is not named: the token names what still exists.
    #[test]
    fn a_token_names_no_surface_that_is_gone() {
        let input = UserInput {
            seat: "seat0",
            serial: 7,
            surface: ("closed", false),
        };
        assert_eq!(
            requests(Some(input)),
            vec![
                TokenRequest::SetSerial {
                    serial: 7,
                    seat: "seat0"
                },
                TokenRequest::Commit
            ]
        );
    }

    /// A token waits until the window was shown, then each is handed back
    /// once, in the order they came; one that comes later waits for the
    /// next turn and is not lost.
    #[test]
    fn a_token_is_handed_back_once_the_window_was_shown() {
        let mut tokens = Tokens::default();
        tokens.grant(token("launcher"));
        tokens.grant(token("asked"));
        assert!(tokens.are_held(), "both wait");
        assert!(tokens.take_due(false).is_empty(), "not mapped yet");
        assert_eq!(tokens.take_due(true), [token("launcher"), token("asked")]);
        assert!(!tokens.are_held(), "handed back");
        assert!(tokens.take_due(true).is_empty(), "each is used once");
        tokens.grant(token("later"));
        assert_eq!(tokens.take_due(true), [token("later")]);
    }

    /// A window that asks for attention asks for one token however often it
    /// asks, and none is handed back for a request it took back, on its way or
    /// held.
    ///
    /// Red-check: keep the token of a request that was taken back, or ask for
    /// a token at each request.
    /// ```diff
    /// src/window/linux/wayland/activation.rs
    /// -        self.attention = self.attention.take().filter(|_| asks);
    /// +        self.attention = self.attention.take();
    /// ```
    /// ```diff
    /// src/window/linux/wayland/activation.rs
    /// -        !std::mem::replace(&mut self.asks_attention, asks) && asks
    /// +        self.asks_attention = asks;
    /// +        asks
    /// ```
    #[test]
    fn an_attention_that_was_taken_back_hands_no_token_back() {
        use TokenPurpose::{Activation, Attention};

        let mut tokens = Tokens::default();
        assert!(tokens.ask_attention(true));
        assert!(!tokens.ask_attention(true), "one is on its way");
        tokens.answered(Attention, token("first"));
        assert!(!tokens.ask_attention(false), "held, not mapped yet");
        assert!(tokens.take_due(true).is_empty(), "taken back while held");

        assert!(tokens.ask_attention(true));
        assert!(!tokens.ask_attention(false));
        tokens.answered(Attention, token("second"));
        tokens.answered(Activation, token("activation"));
        assert_eq!(
            tokens.take_due(true),
            [token("activation")],
            "taken back on its way"
        );

        assert!(tokens.ask_attention(true));
        tokens.answered(Attention, token("third"));
        assert_eq!(tokens.take_due(true), [token("third")]);
        assert!(tokens.ask_attention(true), "a new request, a new token");
    }
}

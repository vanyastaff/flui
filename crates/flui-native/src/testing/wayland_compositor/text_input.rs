//! The seat's text input of the scripted compositor (`zwp_text_input_v3`): the step that moves it to
//! a popup and what the input method there writes, and where the client says its caret is.

use wayland_protocols::wp::text_input::zv3::server::zwp_text_input_manager_v3::{
    self, ZwpTextInputManagerV3,
};
use wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{self, ZwpTextInputV3};
use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use super::Compositor;

/// A text input a client made.
pub(super) struct TextInput {
    object: ZwpTextInputV3,
    /// How often it was committed: the serial a `done` names.
    commits: u32,
    /// The surface it is in.
    entered: Option<WlSurface>,
}

impl Compositor {
    /// The seat's text input enters popup `number`, as it does with the keyboard of one that grabs.
    pub(super) fn text_input_enters_popup(&mut self, number: u32) {
        let Some(surface) = self.popup_surface(number).cloned() else {
            return;
        };
        for input in &mut self.text_inputs {
            if let Some(left) = input.entered.replace(surface.clone()) {
                input.object.leave(&left);
            }
            input.object.enter(&surface);
        }
    }

    /// The input method writes `text`.
    pub(super) fn input_method_writes(&self, text: &str) {
        for input in &self.text_inputs {
            input.object.commit_string(Some(text.to_owned()));
            input.object.done(input.commits);
        }
    }
}

impl GlobalDispatch<ZwpTextInputManagerV3, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpTextInputManagerV3>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpTextInputManagerV3, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpTextInputManagerV3,
        request: zwp_text_input_manager_v3::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_text_input_manager_v3::Request::GetTextInput { id, .. } = request {
            let object = data_init.init(id, ());
            state.text_inputs.push(TextInput {
                object,
                commits: 0,
                entered: None,
            });
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        object: &ZwpTextInputV3,
        request: zwp_text_input_v3::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_text_input_v3::Request::SetCursorRectangle { x, y, .. } => {
                state.shared.note(|heard| heard.carets.push((x, y)));
            }
            zwp_text_input_v3::Request::Commit => {
                let mut inputs = state.text_inputs.iter_mut();
                if let Some(input) = inputs.find(|held| held.object.id() == object.id()) {
                    input.commits = input.commits.wrapping_add(1);
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, object: &ZwpTextInputV3, (): &()) {
        (state.text_inputs).retain(|held| held.object.id() != object.id());
    }
}

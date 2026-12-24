//! What the pipelines of each kind of draw are made from: the shape's per
//! blend mode, geometry and sample count, the runs', the gradients', the
//! textures', an application's programs' with the table of the registered
//! ones, and the driver's pipeline cache kept between runs. The set a painter
//! finds them through is `replay`'s, the device's table `device`'s, and the
//! threads that build ahead `gpu_context`'s.

pub(crate) mod effects;
pub(crate) mod external_yuv;
pub(crate) mod fragment_program;
pub(crate) mod registered;
pub(crate) mod runs;
pub(crate) mod samplers;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod store;
pub(crate) mod textures;
pub(crate) mod unit_quad;
pub(crate) mod variants;

/// Logs a caught panic that nobody resumes and discards its payload.
///
/// The text is copied and the payload discarded before the event, and the
/// event is contained: a subscriber is user code, and its panic here would
/// become the caller's, whose work the first panic was kept away from.
pub(crate) fn discard_logged(payload: Box<dyn std::any::Any + Send>, what: &'static str) {
    use flui_foundation::panic::{FirstPanic, discard_payload, payload_text};

    let text = payload_text(&*payload)
        .unwrap_or("<non-text payload>")
        .to_owned();
    discard_payload(payload);
    let mut logged = FirstPanic::new();
    logged.contain(|| tracing::error!(panic = text, "{what}"));
    if let Some(payload) = logged.into_payload() {
        discard_payload(payload);
    }
}

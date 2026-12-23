//! A screenshot as a model reads it. A pixel of the image is a logical pixel of the window, the
//! unit every call's point is in, so a point read off the image is the point to tap; where the
//! budget takes less, the answer's `scale` says how many of the image's pixels one is.

use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::window::{Pixels, Screenshot};
use serde_json::{Value, json};

use super::budget::Budget;
use crate::pixels::{Image, codec};

/// What an MCP client shows an image by.
pub(super) const MEDIA: &str = "image/png";

/// The PNG of the capture `answer` describes and `pixels` holds, small enough for `budget`;
/// `answer` then describes the image sent.
pub(super) fn fit(
    answer: &mut Value,
    pixels: Vec<u8>,
    budget: Budget,
) -> Result<Vec<u8>, Box<ErrorObject>> {
    let unread = |why: String| {
        let why = format!("the app's screenshot cannot be read: {why}");
        Box::new(ErrorObject::new(ErrorCode::Platform, why))
    };
    let mut shot = serde_json::from_value::<Screenshot>(answer.clone())
        .map_err(|error| unread(error.to_string()))?;
    shot.pixels = Pixels::rgba8(pixels);
    // The capture's pixels to a point of the window.
    let density = Some(shot.scale)
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(1.0);
    let image = Image::of_screenshot(shot).map_err(|error| unread(error.to_string()))?;
    let points = |pixels: u32| f64::from(pixels) / density;
    // A pixel for each point, or every pixel there is where the display has fewer.
    let wanted = |pixels: u32| (points(pixels).min(f64::from(pixels)).round() as u32).max(1);
    let wanted = (wanted(image.width()), wanted(image.height()));
    let (width, height) = budget.image(wanted.0, wanted.1);
    let scale = if density >= 1.0 && (width, height) == wanted {
        1.0
    } else {
        f64::from(width) / points(image.width())
    };
    let image = if (width, height) == (image.width(), image.height()) {
        image
    } else {
        image
            .shrunk(width, height)
            .map_err(|error| unread(error.to_string()))?
    };
    let png = codec::encode(&image).map_err(|error| unread(error.to_string()))?;
    answer["width"] = json!(width);
    answer["height"] = json!(height);
    answer["scale"] = json!(scale);
    answer["blob"]["bytes"] = json!(png.len());
    answer["blob"]["media"] = json!(MEDIA);
    Ok(png)
}

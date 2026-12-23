//! What a screenshot is on either side of a connection.

use flui_protocol::framing::BlobId;
use flui_protocol::window::{BlobRef, CaptureSource, Pixels, Screenshot};

/// In process a screenshot carries its pixels and announces no payload. Announced, it names the
/// payload that follows and has let its pixels go into it, so nothing holds them twice.
#[test]
fn an_announced_screenshot_names_its_payload_and_lets_its_pixels_go() {
    let rgba = vec![7; 2 * 3 * 4];
    let taken = Screenshot::new(
        CaptureSource::Presented,
        2,
        3,
        1.5,
        Pixels::rgba8(rgba.clone()),
    );
    assert_eq!((taken.width, taken.height, taken.scale), (2, 3, 1.5));
    assert_eq!(taken.pixels.as_rgba8(), rgba);
    assert_eq!(
        taken.blob,
        BlobRef::new(BlobId::new(0), 0, "image/x-rgba8"),
        "no connection numbers a payload 0"
    );
    assert_eq!(
        format!("{:?}", taken.pixels),
        "Pixels(24 bytes)",
        "a log line does not hold them"
    );

    let (sent, payload) = taken.announced(BlobId::new(4));
    assert_eq!(payload, rgba);
    assert_eq!(sent.blob, BlobRef::new(BlobId::new(4), 24, "image/x-rgba8"));
    assert_eq!(sent.pixels.as_rgba8(), [0_u8; 0]);
    assert_eq!((sent.width, sent.height, sent.scale), (2, 3, 1.5));
}

//! Plays the viewer's loop with no window and writes what it shows as pictures:
//! `cargo run -p flui-host-loop -- <directory>`.
//!
//! The time is simulated: sixty steps a second, whatever a step takes. After two seconds the
//! button is pressed, the cube stops, and the loop sleeps as long as the interface lets it.

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_embed::{NextTurn, PaintError};
use flui_foundation::geometry::{Offset, Size};
use host_loop::{Canvas, Gpu, PICTURE, Viewer};
use web_time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(directory) = std::env::args_os().nth(1).map(PathBuf::from) else {
        return Err("usage: host-loop <directory>".into());
    };
    std::fs::create_dir_all(&directory)?;

    let size = Size::new(960, 600);
    let start = Instant::now();
    let woken = Arc::new(AtomicBool::new(false));
    let wake = Arc::clone(&woken);
    let mut viewer = Viewer::try_new(Gpu::try_new()?, size, start, move || {
        wake.store(true, Ordering::SeqCst);
    })?;
    let mut canvas = Canvas::new(viewer.gpu(), size);

    let (mut written, mut next) = (0, NextTurn::Now);
    for tick in 0..240_u32 {
        let now = start + PICTURE * tick;
        // What a window system would hand the loop.
        let pressed = matches!(tick, 120 | 124);
        if pressed {
            viewer.press(tick == 120, Offset::new(97.0, 65.0), now);
        }
        // An application with a window waits here, for `next`, its events or the wake.
        let due = match next {
            NextTurn::Now => true,
            NextTurn::At(at) => at <= now,
            NextTurn::WhenWoken => false,
        };
        if !(due || pressed || woken.swap(false, Ordering::SeqCst)) {
            continue;
        }
        let step = match viewer.step(now, &canvas.view) {
            Ok(step) => step,
            Err(PaintError::DeviceLost) => {
                viewer.replace_device(Gpu::try_new()?)?;
                canvas = Canvas::new(viewer.gpu(), size);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        next = step.next;
        if step.drew && tick % 12 == 0 {
            let path = directory.join(format!("{tick:03}.png"));
            let mut encoder = png::Encoder::new(
                File::create(path)?,
                size.width.unsigned_abs(),
                size.height.unsigned_abs(),
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            (encoder.write_header()?).write_image_data(&canvas.pixels(viewer.gpu()))?;
            written += 1;
        }
    }
    println!("{written} pictures in {}", directory.display());
    Ok(())
}

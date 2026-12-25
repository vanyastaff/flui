//! GPU texture and staging-buffer readback helpers (ADR-0458 §3 M1).

use crate::{
    device::{domain::DeviceDomain, encoder::FrameEncoder},
    error::{Error, Result},
};

/// How long a readback waits for its submission before it reports the GPU stalled.
///
/// Generous against a software rasterizer on a loaded CI runner, and far below the time nextest
/// ends a test at, so a stall is a failure the caller sees, not a process that never returns. The
/// crate's own tests wait longer: WARP, which draws them on a Windows machine without a GPU, takes
/// over a minute to compile the shader of an antialiased clip at its first draw.
pub(crate) const READBACK_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 300 } else { 60 });

/// The readback's poll: wait for `submission` (the copy the capture just
/// submitted), or for every submission when wgpu gave no index for it (a
/// submission that did not start), at most [`READBACK_TIMEOUT`].
///
/// Generic over the index (`wgpu::PollType` is this enum at
/// `wgpu::SubmissionIndex`) so a test can inspect the wait without a device.
pub(crate) const fn readback_wait<T>(submission: Option<T>) -> wgpu::wgt::PollType<T> {
    wgpu::wgt::PollType::Wait {
        submission_index: submission,
        timeout: Some(READBACK_TIMEOUT),
    }
}

/// The readback wait's outcome as the capture's result: a wait that ran out
/// is [`Error::ReadbackTimedOut`], one a backend cannot serve is
/// [`Error::CannotWait`]; a wrong submission index cannot happen, because the
/// index is the one the copy's own submit returned.
pub(crate) fn readback_wait_outcome(
    polled: &std::result::Result<wgpu::PollStatus, wgpu::PollError>,
    waited: std::time::Duration,
) -> Result<()> {
    match polled {
        Ok(_) => Ok(()),
        Err(wgpu::PollError::Timeout) => Err(Error::ReadbackTimedOut { waited }),
        // A backend that cannot block (WebGPU, where the browser drives
        // progress) answers every wait so; the readback cannot complete there.
        Err(wgpu::PollError::CantWait) => Err(Error::CannotWait),
        Err(wgpu::PollError::WrongSubmissionIndex(requested, completed)) => unreachable!(
            "BUG: the readback waits on the index its own submit returned, yet wgpu \
             reported index {requested} (last completed {completed}) as never submitted"
        ),
    }
}

/// Waits for every submission on `domain`'s device, at most
/// [`READBACK_TIMEOUT`], and retires what each held.
pub(crate) fn drain(domain: &DeviceDomain) -> Result<()> {
    readback_wait_outcome(&domain.device().poll(readback_wait(None)), READBACK_TIMEOUT)?;
    domain.poll();
    Ok(())
}

/// Maps `slice` of a readback staging buffer for reading once `submission`,
/// the copy into it, has finished, waiting at most [`READBACK_TIMEOUT`].
pub(crate) fn map_for_read(
    device: &wgpu::Device,
    slice: wgpu::BufferSlice<'_>,
    submission: Option<wgpu::SubmissionIndex>,
) -> Result<()> {
    let (answer, answered) =
        std::sync::mpsc::sync_channel::<std::result::Result<(), wgpu::BufferAsyncError>>(1);
    slice.map_async(wgpu::MapMode::Read, move |outcome| {
        // A send fails only when the wait below gave up and dropped the
        // receiver; that readback already answered `ReadbackTimedOut`.
        answer.send(outcome).ok();
    });
    readback_wait_outcome(&device.poll(readback_wait(submission)), READBACK_TIMEOUT)?;
    match answered.try_recv() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(wgpu::BufferAsyncError)) => Err(Error::DeviceLost),
        Err(not_answered) => unreachable!(
            "BUG: wgpu runs a map's callback by the time a wait for the submission \
             that last used the buffer returns, yet the readback's map is \
             unanswered ({not_answered})"
        ),
    }
}

/// Copies a 4-byte-per-pixel RGBA texture back to tightly packed host bytes.
pub(crate) fn readback_rgba(
    domain: &DeviceDomain,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>> {
    readback_texels(domain, texture, width, height, 4)
}

/// Copies a texture back to tightly packed host bytes with `bytes_per_pixel`
/// per texel.
pub(crate) fn readback_texels(
    domain: &DeviceDomain,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bytes_per_pixel: u64,
) -> Result<Vec<u8>> {
    domain.poll();
    let device = domain.device();
    let align = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let unpadded_row_bytes = u64::from(width) * bytes_per_pixel;
    let padded_row_bytes = unpadded_row_bytes.div_ceil(align) * align;

    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("FLUI Headless Capture Readback Staging"),
        size: padded_row_bytes * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = FrameEncoder::new(device, Some("FLUI Headless Capture Readback Encoder"));
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(u32::try_from(padded_row_bytes).expect(
                    "BUG: every capture bounds width by max_texture_dimension_2d \
                         before readback",
                )),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let copied = domain.submit(domain.prepare(encoder.finish(), Vec::new())?)?;

    map_for_read(device, staging.slice(..), copied)?;

    let mapped = staging.slice(..).get_mapped_range().expect(
        "BUG: readback staging buffer must be mapped; map_for_read answered Ok for \
             this same slice",
    );
    let tight_size = (unpadded_row_bytes * u64::from(height)) as usize;
    let mut pixels = Vec::with_capacity(tight_size);
    for row in 0..u64::from(height) {
        let start = (row * padded_row_bytes) as usize;
        let end = start + unpadded_row_bytes as usize;
        pixels.extend_from_slice(&mapped[start..end]);
    }
    drop(mapped);
    debug_assert_eq!(
        pixels.len(),
        tight_size,
        "the de-padded readback must be exactly width*height*bytes_per_pixel"
    );
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[cfg(feature = "testing")]
    use super::map_for_read;
    use super::readback_wait_outcome;
    use crate::error::Error;

    /// A wait that ran out and a wait the backend cannot serve are different
    /// answers: the first may be asked again, the second never succeeds.
    #[test]
    fn a_readback_that_cannot_wait_is_told_from_one_that_ran_out() {
        let waited = Duration::from_secs(5);
        let outcome = |polled| readback_wait_outcome(&polled, waited);
        assert!(outcome(Ok(wgpu::PollStatus::QueueEmpty)).is_ok());
        assert!(matches!(
            outcome(Err(wgpu::PollError::Timeout)),
            Err(Error::ReadbackTimedOut { waited: told }) if told == waited
        ));
        assert!(matches!(
            outcome(Err(wgpu::PollError::CantWait)),
            Err(Error::CannotWait)
        ));
    }

    /// A readback whose device is gone answers `DeviceLost`: wgpu refuses the
    /// map, and no slice is read.
    ///
    /// `Device::destroy` makes the device invalid at once, the state a lost
    /// device is in, so wgpu refuses the map on every backend without waiting
    /// for a driver to drop the device.
    #[cfg(feature = "testing")]
    #[test]
    fn a_readback_on_a_destroyed_device_answers_device_lost() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("readback of a destroyed device")
        else {
            return;
        };
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("destroyed device staging"),
            size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let submitted = queue.submit(std::iter::empty());
        device.destroy();

        let mapped = map_for_read(&device, staging.slice(..), submitted);

        assert!(
            matches!(mapped, Err(Error::DeviceLost)),
            "a map refused because the device is gone is DeviceLost, got {mapped:?}"
        );
    }
}

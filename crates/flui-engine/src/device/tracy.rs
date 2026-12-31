//! Tracy GPU zones from a slot's timestamp ring (ADR-0459 §3).
//!
//! Each slot has its own Tracy GPU context, made when a viewer is first
//! connected and kept until the slot's ring goes with its device. A slot's
//! frames are submitted and read back in order, so its context receives
//! timestamps in increasing order, as `tracy-client` requires. Zones are
//! made at readback, only for pairs the ring's discard keeps, each with both
//! stamps uploaded at once, so no zone is left open and no discarded pair
//! reaches Tracy.
//!
//! Contexts exist on Vulkan, Direct3D 12 and native OpenGL only: Metal's
//! timestamps are the ones gfx-rs/wgpu#9414 and #11237 report wrong,
//! `wgpu-profiler`'s issue 107 hangs Tracy's calibration there, and
//! `tracy-client` 0.19 has no Metal or WebGPU context type.

use flui_foundation::ShortSort as _;
use std::time::Duration;

use tracy_client::{Client, GpuContext, GpuContextType};

use super::timestamps::{PASS_PAIRS, kept_pair};

/// A slot that drew nothing for longer than this is recalibrated at its next
/// timed frame: GPU clocks reset in low-power states.
const RECALIBRATE_AFTER: Duration = Duration::from_millis(100);

/// The span of a frame's passes, with the last instant before the queue was handed the frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameStamps {
    pub(crate) begin: u64,
    pub(crate) end: u64,
    pub(crate) submitted_at: Option<web_time::Instant>,
}

/// One zone a readback uploads: its label and its two stamps, in ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Zone {
    pub(crate) label: &'static str,
    pub(crate) begin: u64,
    pub(crate) end: u64,
}

/// The zones a frame's readback uploads: the frame's own, then each pass's in
/// GPU execution order, every one a pair the ring's discard keeps inside the
/// frame's bracket. A frame whose own pair is discarded uploads nothing: its
/// passes have no frame to sit in, and its stamps cannot calibrate the
/// context.
pub(crate) fn kept_zones(
    frame: FrameStamps,
    passes: impl Iterator<Item = (&'static str, u64, u64)>,
) -> Option<(Zone, impl Iterator<Item = Zone>)> {
    kept_pair(frame.begin, frame.end)?;
    let frame_zone = Zone {
        label: "frame",
        begin: frame.begin,
        end: frame.end,
    };
    let mut ordered = [Zone {
        label: "",
        begin: 0,
        end: 0,
    }; PASS_PAIRS];
    let mut count = 0_usize;
    for (label, begin, end) in passes {
        if count >= PASS_PAIRS {
            break;
        }
        if kept_pair(begin, end).is_some() && begin >= frame.begin && end <= frame.end {
            ordered[count] = Zone { label, begin, end };
            count += 1;
        }
    }
    ordered[..count].sort_short_by_key(|zone| (zone.begin, zone.end));
    let mut cursor = frame.begin;
    let mut monotonic = 0_usize;
    for index in 0..count {
        let mut zone = ordered[index];
        zone.begin = zone.begin.max(cursor);
        if kept_pair(zone.begin, zone.end).is_some() {
            cursor = zone.end;
            ordered[monotonic] = zone;
            monotonic += 1;
        }
    }
    Some((frame_zone, ordered.into_iter().take(monotonic)))
}

/// The Tracy context type of `backend`; `None` where Tracy gets no context.
fn context_type(backend: wgpu::Backend) -> Option<GpuContextType> {
    match backend {
        wgpu::Backend::Vulkan => Some(GpuContextType::Vulkan),
        wgpu::Backend::Dx12 => Some(GpuContextType::Direct3D12),
        wgpu::Backend::Gl => Some(GpuContextType::OpenGL),
        _ => None,
    }
}

/// One slot's Tracy GPU context and what calibrates it.
pub(crate) struct SlotZones {
    /// The slot's backend, which names its Tracy context type.
    backend: wgpu::Backend,
    period_ns: f64,
    context: Option<GpuContext>,
    /// The process ran out of Tracy GPU contexts (255): the slot said so once
    /// and sends no zones.
    refused: bool,
    /// When the queue took the slot's last timed frame.
    last_submitted: Option<web_time::Instant>,
}

impl SlotZones {
    pub(crate) fn new(device: &wgpu::Device, period_ns: f64) -> Self {
        Self {
            backend: device.adapter_info().backend,
            period_ns,
            context: None,
            refused: false,
            last_submitted: None,
        }
    }

    /// Whether a Tracy viewer is connected: the slots arm their pass scopes
    /// while one is.
    pub(crate) fn viewer_connected() -> bool {
        Client::is_connected()
    }

    /// The GPU's clock now, estimated from `frame`'s first stamp and the CPU
    /// instant before its submission: the error is the idle queue's
    /// submit-to-start latency, and nothing waits on the GPU.
    fn gpu_now(&self, frame: FrameStamps) -> i64 {
        let since = frame
            .submitted_at
            .map_or(Duration::ZERO, |submitted| submitted.elapsed());
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "ticks of a positive, finite period over a frame's latency are far below 2^53"
        )]
        let ticks = (since.as_nanos() as f64 / self.period_ns) as u64;
        i64::try_from(frame.begin.saturating_add(ticks)).unwrap_or(i64::MAX)
    }

    /// Uploads a frame read back from the slot's ring and its pass scopes.
    pub(crate) fn frame(
        &mut self,
        frame: FrameStamps,
        passes: impl Iterator<Item = (&'static str, u64, u64)>,
    ) {
        if context_type(self.backend).is_none() || self.refused || !Self::viewer_connected() {
            return;
        }
        let Some((frame_zone, passes)) = kept_zones(frame, passes) else {
            return;
        };
        let idle = match (self.last_submitted, frame.submitted_at) {
            (Some(last), Some(now)) => now.saturating_duration_since(last) > RECALIBRATE_AFTER,
            _ => false,
        };
        self.last_submitted = frame.submitted_at.or(self.last_submitted);
        let gpu_now = self.gpu_now(frame);
        if let Some(context) = self.context.as_ref() {
            if idle {
                context.sync_gpu_time(gpu_now);
            }
        } else {
            let (Some(client), Some(kind)) = (Client::running(), context_type(self.backend)) else {
                return;
            };
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Tracy takes the period as f32; a tick is nanoseconds, far inside its range"
            )]
            let period = self.period_ns as f32;
            match client.new_gpu_context(Some("FLUI slot"), kind, gpu_now, period) {
                Ok(context) => self.context = Some(context),
                Err(error) => {
                    self.refused = true;
                    tracing::warn!(
                        target: "flui.gpu",
                        %error,
                        "Tracy refused a GPU context for the slot; it sends no GPU zones"
                    );
                    return;
                }
            }
        }
        let Some(context) = self.context.as_ref() else {
            return;
        };
        let ticks = |stamp: u64| i64::try_from(stamp).unwrap_or(i64::MAX);
        let Ok(mut frame_span) =
            context.span_alloc(frame_zone.label, "flui_engine", file!(), line!())
        else {
            return;
        };
        frame_span.upload_timestamp_start(ticks(frame_zone.begin));
        for zone in passes {
            let Ok(mut span) = context.span_alloc(zone.label, "flui_engine", file!(), line!())
            else {
                break;
            };
            span.end_zone();
            span.upload_timestamp_start(ticks(zone.begin));
            span.upload_timestamp_end(ticks(zone.end));
        }
        frame_span.end_zone();
        frame_span.upload_timestamp_end(ticks(frame_zone.end));
    }
}

/// Marks a presented frame for a connected viewer.
pub(crate) fn mark_presented_frame() {
    if let Some(client) = Client::running() {
        client.frame_mark();
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameStamps, Zone, kept_zones};

    /// A pair the ring's discard drops makes no zone: a pass with a stamp of
    /// 0 or an end not after its begin is left out, and a frame whose own
    /// pair is dropped uploads nothing at all.
    ///
    /// Red-check: upload every pass without `kept_pair` in `kept_zones`, and the
    /// empty and the reversed pass reach Tracy.
    /// ```diff
    /// src/device/tracy.rs
    /// -        if kept_pair(begin, end).is_some() && begin >= frame.begin && end <= frame.end {
    /// +        if begin >= frame.begin && end <= frame.end {
    /// @@
    /// -        if kept_pair(zone.begin, zone.end).is_some() {
    /// +        if true {
    /// ```
    #[test]
    fn a_discarded_pair_creates_no_zone() {
        let frame = FrameStamps {
            begin: 100,
            end: 900,
            submitted_at: None,
        };
        let passes = [
            ("second", 400, 450),
            ("kept", 200, 300),
            ("overlapping", 250, 350),
            ("subsumed", 310, 340),
            ("unwritten", 0, 400),
            ("reversed", 500, 450),
            ("empty", 600, 600),
            ("before_frame", 50, 150),
            ("after_frame", 850, 950),
        ];
        let (frame_zone, zones) = kept_zones(frame, passes.into_iter()).expect("the frame is kept");
        assert_eq!(
            frame_zone,
            Zone {
                label: "frame",
                begin: 100,
                end: 900
            }
        );
        assert_eq!(
            zones.collect::<Vec<_>>(),
            [
                Zone {
                    label: "kept",
                    begin: 200,
                    end: 300
                },
                Zone {
                    label: "overlapping",
                    begin: 300,
                    end: 350
                },
                Zone {
                    label: "second",
                    begin: 400,
                    end: 450
                },
            ]
        );

        let dropped = FrameStamps {
            begin: 0,
            end: 900,
            submitted_at: None,
        };
        assert!(
            kept_zones(dropped, passes.into_iter()).is_none(),
            "a frame without its first stamp uploads no zone"
        );
    }
}

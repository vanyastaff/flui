//! [`GpuFault`]: the kind of GPU error a frame's own work raised, as the raster
//! side hands it back to the runtime that produced the frame (ADR-0460 §2).
//!
//! It lives here, beside [`GpuFrameTime`](crate::GpuFrameTime), because it
//! crosses the same boundary: the engine reads it from the device and the
//! runtime, which has no GPU edge (ADR-0083), reports it as the frame's
//! failure.

/// The kind of the first GPU error a frame's work raised: what the device
/// refused while the frame allocated, encoded or submitted its work.
///
/// The first error in time names the cause: an allocation that runs out of
/// memory returns an invalid object, and a later use of it is refused as a
/// validation error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GpuFault {
    /// The device could not allocate what the frame asked for.
    OutOfMemory,
    /// The device refused a call of the frame as invalid.
    Validation,
    /// The device failed internally (a pipeline it could not build).
    Internal,
}

impl GpuFault {
    /// The fault's name, as a log line, a report or an agent's log entry
    /// writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::OutOfMemory => "out_of_memory",
            Self::Validation => "validation",
            Self::Internal => "internal",
        }
    }
}

impl std::fmt::Display for GpuFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

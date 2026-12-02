//! Submission and quota handoff for a frame its caller encodes and submits
//! itself (the tests and benches).

use std::sync::Arc;

use super::WgpuPainter;
use crate::{
    device::domain::{DeviceDomain, PreparedPermit},
    error::EngineResult,
};

impl WgpuPainter {
    pub(crate) fn domain(&self) -> &Arc<DeviceDomain> {
        &self.domain
    }

    /// Submit the encoder containing this painter's prepared draws.
    ///
    /// Call inside a successful `begin_frame` / [`Self::finish_frame`]
    /// pair, after `render_to_view`. This does not finish the frame or
    /// wait for GPU completion. On failure discard other unsubmitted encoders
    /// and call `finish_frame`; already submitted work remains owned until retirement.
    ///
    /// Transfers prepared resource charges to GPU completion. The encoder must
    /// contain every draw prepared since the previous submission. Raw device,
    /// queue and encoder access is a trusted caller contract; arbitrary external
    /// allocations and submissions are outside the painter's prepared-resource quota.
    ///
    /// # Errors
    /// Returns a resource admission, owner, or device-progress failure. On failure
    /// the consumed encoder is discarded; work already submitted still retires.
    pub(crate) fn submit_encoder(
        &mut self,
        encoder: crate::frame::encoder::FrameEncoder,
    ) -> EngineResult<wgpu::SubmissionIndex> {
        self.submit_frame_encoder(encoder, Vec::new())
    }

    pub(crate) fn submit_frame_encoder(
        &mut self,
        encoder: crate::frame::encoder::FrameEncoder,
        mut permits: Vec<Arc<PreparedPermit>>,
    ) -> EngineResult<wgpu::SubmissionIndex> {
        self.domain.poll()?;
        permits.extend(self.resources.take_prepared_permits());
        let leases = self.resources.take_external_leases();
        let prepared =
            self.domain
                .prepare_with_external_leases(vec![encoder.finish()], permits, leases)?;
        Ok(self.domain.submit(prepared)?)
    }

    /// Preserve accounting for trusted callers that submit directly to the queue.
    pub(super) fn retire_prepared_after_external_submit(&mut self) {
        let permits = self.resources.take_prepared_permits();
        let leases = self.resources.take_external_leases();
        self.domain
            .retire_resources_after_previous_submissions(permits, leases);
    }
}

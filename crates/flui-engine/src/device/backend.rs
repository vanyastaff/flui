//! Which GPU backend the renderer draws with, and the order it tries them in
//! (ADR-0244 §1, ADR-0404).
//!
//! The GPU API is a probe, not a floor: whether a device has a working Vulkan
//! driver or a browser a WebGPU adapter depends on the device, so the renderer
//! asks for the preferred backend and falls back to GLES 3.0 (WebGL2 on the
//! web, where the build names the `webgl2` feature) when no adapter answers.
//! Each attempt has an instance of its own for
//! that one backend, because a combined backend mask does not retry: on the
//! web, wgpu commits to its WebGPU context as soon as `navigator.gpu` exists,
//! so a browser that exposes it but returns no adapter reaches WebGL2 only
//! through a second, GL-only instance.

use std::fmt;

pub use crate::error::{BackendFailure, BackendRefusal, GpuBackend};

/// One backend the renderer tries: an instance over `backends` alone, asking
/// for the software adapter when `software` is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub(crate) backend: GpuBackend,
    pub(crate) backends: wgpu::Backends,
    pub(crate) software: bool,
}

/// The targets that share an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    /// macOS and iOS.
    Apple,
    /// Windows.
    Windows,
    /// Linux and Android, and a target FLUI names no backend for.
    Vulkan,
    /// The web.
    Web,
}

impl Family {
    /// The family of the target this is built for.
    pub(crate) const CURRENT: Self = if cfg!(any(target_os = "macos", target_os = "ios")) {
        Self::Apple
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else if cfg!(target_arch = "wasm32") {
        Self::Web
    } else {
        Self::Vulkan
    };

    /// The backends this family tries, preferred first.
    pub(crate) const fn order(self) -> &'static [Attempt] {
        match self {
            Self::Apple => &[Attempt {
                backend: GpuBackend::Metal,
                backends: wgpu::Backends::METAL,
                software: false,
            }],
            Self::Windows => &[
                Attempt {
                    backend: GpuBackend::Dx12,
                    backends: wgpu::Backends::DX12,
                    software: false,
                },
                Attempt {
                    backend: GpuBackend::Dx12Warp,
                    backends: wgpu::Backends::DX12,
                    software: true,
                },
            ],
            Self::Vulkan => &[
                Attempt {
                    backend: GpuBackend::Vulkan,
                    backends: wgpu::Backends::VULKAN,
                    software: false,
                },
                Attempt {
                    backend: GpuBackend::Gl,
                    backends: wgpu::Backends::GL,
                    software: false,
                },
            ],
            Self::Web => web_order(cfg!(feature = "webgl2")),
        }
    }
}

/// The web's order: WebGPU, then WebGL2 in an instance of its own where the
/// build names the `webgl2` feature (ADR-0404). Without it wgpu links no GL
/// backend on the web, so the order asks WebGPU alone and a browser that gives
/// no WebGPU adapter is refused with that one failure.
const fn web_order(webgl2: bool) -> &'static [Attempt] {
    const WEBGPU: Attempt = Attempt {
        backend: GpuBackend::WebGpu,
        backends: wgpu::Backends::BROWSER_WEBGPU,
        software: false,
    };
    const WEBGL2: Attempt = Attempt {
        backend: GpuBackend::WebGl2,
        backends: wgpu::Backends::GL,
        software: false,
    };
    if webgl2 { &[WEBGPU, WEBGL2] } else { &[WEBGPU] }
}

/// How one attempt refused: the step and wgpu's words for it.
#[derive(Debug)]
pub(crate) struct AttemptRefusal {
    pub(crate) reason: BackendRefusal,
    pub(crate) detail: String,
}

impl AttemptRefusal {
    /// A refusal at `reason`, with `error`'s text as its detail.
    pub(crate) fn new(reason: BackendRefusal, error: impl fmt::Display) -> Self {
        Self {
            reason,
            detail: error.to_string(),
        }
    }
}

/// The attempts still to ask and why each asked one failed: one probe's walk over the backends,
/// whichever threads its steps run on.
#[derive(Debug)]
pub(crate) struct Walk {
    left: std::collections::VecDeque<Attempt>,
    failures: Vec<BackendFailure>,
}

impl Walk {
    pub(crate) fn over(attempts: &[Attempt]) -> Self {
        Self {
            left: attempts.iter().copied().collect(),
            failures: Vec::with_capacity(attempts.len()),
        }
    }

    /// The next backend to ask; `None` once every one refused.
    pub(crate) fn next_attempt(&mut self) -> Option<Attempt> {
        self.left.pop_front()
    }

    /// Record and log why `attempt` gave no device.
    pub(crate) fn refused(
        &mut self,
        attempt: Attempt,
        AttemptRefusal { reason, detail }: AttemptRefusal,
    ) {
        tracing::warn!(
            backend.public = %attempt.backend,
            reason.public = %reason,
            detail.public = %detail,
            "GPU backend unavailable"
        );
        self.failures.push(BackendFailure {
            backend: attempt.backend,
            reason,
            detail,
        });
    }

    /// Why each backend asked so far gave no device.
    pub(crate) fn into_failures(self) -> Vec<BackendFailure> {
        self.failures
    }
}

/// The first of `attempts` that `try_one` gets a device from, with the
/// backend it ran on, or why each failed: `try_one` answers an attempt with
/// its device, or with the step that refused it.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) async fn first_answering<T, F, Fut>(
    attempts: &[Attempt],
    mut try_one: F,
) -> Result<(GpuBackend, T), Vec<BackendFailure>>
where
    F: FnMut(Attempt) -> Fut,
    Fut: std::future::Future<Output = Result<T, AttemptRefusal>>,
{
    let mut walk = Walk::over(attempts);
    while let Some(attempt) = walk.next_attempt() {
        match try_one(attempt).await {
            Ok(device) => return Ok((attempt.backend, device)),
            Err(attempt_refusal) => walk.refused(attempt, attempt_refusal),
        }
    }
    Err(walk.into_failures())
}

/// The attempts of `order` that `forced` allows: all of them when nothing is
/// forced, otherwise those whose backend `forced` names. `forced` is
/// wgpu's own `WGPU_BACKEND` (`wgpu::Backends::from_env`), which is how a
/// test runs the same suite on the fallback.
pub(crate) fn attempts(order: &[Attempt], forced: Option<wgpu::Backends>) -> Vec<Attempt> {
    order
        .iter()
        .copied()
        .filter(|attempt| forced.is_none_or(|forced| forced.intersects(attempt.backends)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Attempt, AttemptRefusal, BackendFailure, BackendRefusal, Family, GpuBackend, attempts,
        first_answering, web_order,
    };

    /// Answers the attempts in `answering` with a device and fails the rest,
    /// recording the order it was asked in.
    fn run(
        order: &[Attempt],
        forced: Option<wgpu::Backends>,
        answering: &[GpuBackend],
    ) -> (Vec<GpuBackend>, Result<GpuBackend, Vec<BackendFailure>>) {
        let mut asked = Vec::new();
        let result = pollster::block_on(first_answering(
            &attempts(order, forced),
            |attempt: Attempt| {
                asked.push(attempt.backend);
                let answers = answering.contains(&attempt.backend);
                async move {
                    if answers {
                        Ok(())
                    } else {
                        Err(AttemptRefusal::new(BackendRefusal::NoAdapter, "no adapter"))
                    }
                }
            },
        ))
        .map(|(backend, ())| backend);
        (asked, result)
    }

    /// One row: an order, the backend `WGPU_BACKEND` forces, the backends
    /// that answer, then the order they must be asked in and the one chosen
    /// (`None` when none answers).
    struct Case {
        order: &'static [Attempt],
        forced: Option<wgpu::Backends>,
        answering: &'static [GpuBackend],
        asked: &'static [GpuBackend],
        chosen: Option<GpuBackend>,
    }

    /// The preferred backend first, then GL in an instance of its own (WebGL2
    /// on the web, where the build names `webgl2`), WARP after hardware
    /// Direct3D 12; a forced backend keeps
    /// only its attempts; when none answers, every attempt is named with its
    /// reason.
    #[test]
    fn gpu_backend_fallback_order() {
        use GpuBackend::{Dx12, Dx12Warp, Gl, Metal, Vulkan, WebGl2, WebGpu};

        let case = |order: &'static [Attempt], forced, answering, asked, chosen| Case {
            order,
            forced,
            answering,
            asked,
            chosen,
        };
        let cases = [
            case(
                Family::Vulkan.order(),
                None,
                &[Vulkan, Gl],
                &[Vulkan],
                Some(Vulkan),
            ),
            case(Family::Vulkan.order(), None, &[Gl], &[Vulkan, Gl], Some(Gl)),
            case(
                Family::Vulkan.order(),
                Some(wgpu::Backends::GL),
                &[Vulkan, Gl],
                &[Gl],
                Some(Gl),
            ),
            case(Family::Vulkan.order(), None, &[], &[Vulkan, Gl], None),
            case(
                web_order(true),
                None,
                &[WebGl2],
                &[WebGpu, WebGl2],
                Some(WebGl2),
            ),
            case(web_order(false), None, &[WebGl2], &[WebGpu], None),
            // The web order this build takes: WebGL2 is asked only where the
            // build names `webgl2`.
            case(
                Family::Web.order(),
                None,
                &[],
                if cfg!(feature = "webgl2") {
                    &[WebGpu, WebGl2]
                } else {
                    &[WebGpu]
                },
                None,
            ),
            case(
                Family::Windows.order(),
                None,
                &[Dx12Warp],
                &[Dx12, Dx12Warp],
                Some(Dx12Warp),
            ),
            case(Family::Apple.order(), None, &[Metal], &[Metal], Some(Metal)),
            case(Family::Apple.order(), None, &[], &[Metal], None),
        ];
        let mut failures = Vec::new();
        for (index, case) in cases.iter().enumerate() {
            let (asked, result) = run(case.order, case.forced, case.answering);
            if asked != case.asked {
                failures.push(format!("case {index}: asked {asked:?}"));
            }
            match (result, case.chosen) {
                (Ok(chosen), Some(expected)) if chosen == expected => {}
                (Err(tried), None)
                    if tried
                        .iter()
                        .map(|failure| failure.backend)
                        .collect::<Vec<_>>()
                        == case.asked
                        && tried.iter().all(|failure| {
                            failure.reason == BackendRefusal::NoAdapter
                                && failure.detail == "no adapter"
                        }) => {}
                (result, _) => failures.push(format!("case {index}: {result:?}")),
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Each step that can refuse a backend reaches the host as its own
    /// `BackendRefusal`, with wgpu's words beside it and both in the
    /// failure's text.
    #[test]
    fn each_backend_refusal_reaches_the_host_with_wgpus_words() {
        let rows = [
            (
                BackendRefusal::NoAdapter,
                "Vulkan: no adapter (no Vulkan adapter found)",
            ),
            (
                BackendRefusal::SurfaceUnsupported,
                "Vulkan: no surface for the window (no Vulkan adapter found)",
            ),
            (
                BackendRefusal::DeviceRefused,
                "Vulkan: device refused (no Vulkan adapter found)",
            ),
        ];
        for (refusal, text) in rows {
            let failure = pollster::block_on(first_answering(
                &Family::Vulkan.order()[..1],
                |_: Attempt| async move {
                    Err::<(), _>(AttemptRefusal::new(refusal, "no Vulkan adapter found"))
                },
            ))
            .expect_err("the one attempt refuses");
            assert_eq!(
                failure,
                [BackendFailure {
                    backend: GpuBackend::Vulkan,
                    reason: refusal,
                    detail: "no Vulkan adapter found".to_owned(),
                }],
            );
            assert_eq!(failure[0].to_string(), text);
        }
    }
}

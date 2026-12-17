//! The device the probe chose, as its report names it to the host.

use std::sync::Arc;

use flui_engine::{GpuContext, device::AdapterKind, testing::NoDisplay};

/// What drivers name a rasterizer that runs on the CPU: Mesa's lavapipe
/// (Vulkan, named after its llvmpipe core) and llvmpipe (GL), Google's
/// SwiftShader, and WARP.
const CPU_RASTERIZERS: [&str; 4] = [
    "llvmpipe",
    "lavapipe",
    "SwiftShader",
    "Microsoft Basic Render Driver",
];

/// The probe's device reports the adapter it runs on, and reports it as
/// software exactly when the adapter is a CPU rasterizer: on CI's lavapipe it
/// is `Software`, on a hardware GPU it is not.
#[test]
fn the_probed_device_reports_a_cpu_rasterizer_as_software() {
    let probe = match pollster::block_on(GpuContext::probe(Arc::new(NoDisplay), None)) {
        Ok(probe) => probe,
        Err(error) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                "FLUI_REQUIRE_GPU is set, but the probe gave no device: {error}"
            );
            eprintln!("device_report skipped: no GPU device ({error})");
            return;
        }
    };
    let report = probe
        .device
        .report()
        .expect("a device the probe chose has a report");
    assert!(!report.adapter.is_empty(), "{report:?}");
    let on_the_cpu = CPU_RASTERIZERS
        .iter()
        .any(|name| report.adapter.contains(name));
    assert_eq!(report.kind == AdapterKind::Software, on_the_cpu, "{report}");
}

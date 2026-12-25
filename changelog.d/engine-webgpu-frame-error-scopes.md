### Fixed

- Browser WebGPU frames now push `Internal`, `Validation`, and `OutOfMemory` error scopes and apply asynchronous late GPU faults to settled frames with bounded epoch-keyed tracking, fault-streak escalation, full-surface damage debt, and `FrameFailureKind::GpuFault` reporting (`ADR-0460 §1`).

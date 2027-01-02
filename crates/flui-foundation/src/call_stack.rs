//! Room on the call stack for recursion whose depth the application decides.

/// Runs `f` with room left on the call stack, for each level of a recursion whose depth comes from
/// the application: a render tree, a chain of computed values.
///
/// The thread's own stack is small (1 MiB on the main thread of Windows), and a chain of about a
/// thousand levels overflows it, which ends the process. When fewer than 128 KiB remain, `f` runs
/// on a new segment of 2 MiB from the heap, as rustc's `ensure_sufficient_stack` does. Otherwise a
/// call costs one comparison of the stack pointer. A panic of `f` passes through.
///
/// Under Miri and on wasm32 there is no stack switching: `f` is called directly, and the depth
/// stays bounded by the stack there is.
#[inline]
pub fn ensure_stack<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(any(miri, target_arch = "wasm32"))]
    {
        f()
    }
    #[cfg(not(any(miri, target_arch = "wasm32")))]
    {
        // The red zone covers the frames between two probes: for a render tree the walk's own and
        // the object's `perform_layout` or `paint`, for a computed value its closure. A segment
        // serves many levels.
        stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, f)
    }
}

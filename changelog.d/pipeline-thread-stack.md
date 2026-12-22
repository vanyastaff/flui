### Fixed

- An application on a Windows machine without a GPU no longer ends with a stack overflow while the engine builds its pipelines ahead of the first frame on a recent `Microsoft.Direct3D.WARP`: the engine's threads that create pipelines have a stack of 16 MiB in place of Rust's 2 MiB.

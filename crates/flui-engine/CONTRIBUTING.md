# Contributing to flui-engine

What a change to this crate needs beyond the workspace's [`CONTRIBUTING.md`](../../CONTRIBUTING.md).
[`README.md`](README.md) names the entry points, [`ARCHITECTURE.md`](ARCHITECTURE.md) says how the
crate is built and where each module stands, and
[`docs/agents/render.md`](../../docs/agents/render.md) has the rules a reviewer reads for.

## Build and test

```bash
cargo check  -p flui-engine                                    # the crate
cargo check  -p flui-engine --target wasm32-unknown-unknown    # the web
cargo nextest run -p flui-engine                               # tests without a GPU
cargo nextest run -p flui-engine --features testing            # and those that read pixels back
```

**Run the last one for any change of the frame's path.** The `testing` feature gates the readback
suites, so a run without it does not compile them and stays green on a broken picture. One test, with
its output:

```bash
cargo test -p flui-engine --features testing <part of its name> -- --nocapture
```

Before a pull request:

```bash
cargo fmt --all
cargo clippy -p flui-engine --all-targets --locked -- -D warnings
cargo clippy -p flui-engine --all-targets --locked --features testing,tracy -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p flui-engine --no-deps --document-private-items --features testing
```

Both clippy runs matter: a pull request's CI lints the crate with the features on, and only main lints
it as an application builds it. The same holds for the Windows, Apple and Android halves, which a pull
request does not compile. [Testing](../../docs/testing.md) lists the jobs, the goldens and the
allocation and perf suites.

## Debugging a readback

1. **See whether it ran.** A readback test passes when the machine has no adapter.
   `GITHUB_ACTIONS=true` makes a missing adapter a failure, and `WGPU_BACKEND` names the backend.
   Mesa's lavapipe is enough, and is what CI uses.
2. **Look at the frame.** With `FLUI_READBACK_DUMP_DIR=/tmp/frames` each readback helper writes what it
   read as `<test name>.png`. CI uploads the same images from a failed run.
3. **Compare the routes.** Most shapes have a fast route and a general one. Which of the two is wrong
   says which file to open: `record/batches/` chooses the route, `replay/` draws it.
4. **Capture it.** In a debug build a frame's passes carry named debug groups that RenderDoc, Xcode and
   PIX show. A release build has them with the `debug-groups` feature.

The engine logs through `tracing`: `flui.gpu` for the device, resources and draws, `flui.raster` for
the executor.

## What a change is asked for

- **A new `Layer` or `DrawOp`** does not compile until `layers/dispatcher/` handles it, and then needs
  a golden (`tests/golden/`).
- **A new pipeline** is described in `pipelines/`, built by `PipelineDevice` and put in the warm-up's
  list. Otherwise the first frame that draws with it waits for the driver.
- **A new cache or pool** is a `MemoryHolder` of the ledger and says what replaces an entry and what a
  device rebuild does to it.
- **A new `Error`** gets its row in `executor/verdict.rs`.
- **A public item that takes a blend mode** draws with it in every route. A mode that is accepted and
  dropped on the way has shipped twice.
- **A fast route** has a test that compares it with the general one, under a rotation and a scale that
  is not uniform.
- **A claim about allocations or GPU work** has a test that counts them.

## Rules that a compile does not catch

- **No GPU handle in the Command IR.** `DrawSegment` is `Clone`, which keeps a `PooledTexture` out of
  it. A plain wgpu handle is `Clone` as well, so read the types of a new field.
- **`async` stays at the edges**: opening a device, and reading what an earlier run kept. Recording and
  replay have none.
- **A 0-based slab index and an ID differ.** `LayerId` is the index plus one; a generational key such
  as `RenderId` holds the index as it is.
- **`lyon` stays in `record/` and `etagere` in the atlases.** Their types are not in the Command IR.

## Getting help

- A design question: an [architecture change issue](https://github.com/vanyastaff/flui/issues/new/choose)
  or a discussion.
- A bug: the issue template asks for a reproduction, what you expected and `RUST_LOG=debug` output.
- How Flutter behaves: read its source at the latest stable tag, not from memory
  ([AGENTS.md](../../AGENTS.md), "Design stance").

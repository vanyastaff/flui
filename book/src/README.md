# FLUI

FLUI is a declarative UI framework for Rust, inspired by Flutter's widget-style composition. Its
pipeline is a tree design — immutable `View` configuration → mutable `Element` lifecycle →
layout/paint `RenderObject` → a `Layer` tree built each frame, with a `Semantics` tree alongside
for accessibility → `flui-engine` compositor → `wgpu` GPU — with structure and APIs designed for
Rust. Cross-crate decisions are recorded as ADRs. See
[`AGENTS.md`](https://github.com/vanyastaff/flui/blob/main/AGENTS.md)'s Design stance for the
full policy.

FLUI is pre-release: the framework crates are not on crates.io yet, and APIs change between
commits. The repository README says
[what works today, on which platforms](https://github.com/vanyastaff/flui#status), and
[what comes next](https://github.com/vanyastaff/flui#roadmap).

This book teaches the current development version of FLUI. Start with a checkout and the
[installation guide](getting-started/installation.md); what each platform has been run on is
recorded in the repository's
[platform status](https://github.com/vanyastaff/flui/blob/main/docs/platform-parity.md).
API and feature choices can change between releases.

The book is incomplete. Chapters link to the working examples and reference material where
more detail is needed. Every Rust sample compiles and runs against the `flui` crate as a test of
the repository; the linked source has the required features.

## Where to start

- New to FLUI and want to build an application: [Getting Started](getting-started/installation.md),
  then the [Tutorial](tutorial/first-app.md).
- Ready to change a working example: the [Cookbook](cookbook/overview.md) for forms, async work,
  themes, animation, and testing.
- Choosing a state model or learning how a view becomes a frame:
  [Concepts](concepts/overview.md) and [State](concepts/state.md).
- Coming from Flutter and want the vocabulary mapping first:
  [Flutter → FLUI mapping](mapping.md).
- Want to contribute to FLUI itself: [Contributing to FLUI](getting-started/contributing.md).
- Looking for the deep architectural reasoning, not just the how-to:
  [Architecture](architecture.md).

## Find the right reference

| Need | Source |
|------|--------|
| Runnable applications and feature flags | [Example commands](https://github.com/vanyastaff/flui/blob/main/docs/getting-started.md#run-an-example) |
| Public types and method contracts for your checkout | Run `cargo doc -p flui --no-deps --open`; enable the same features as your application. |
| Widget discovery | [Widget catalog](widgets/catalog.md) |
| Testing an application without a native window | [Testing recipe](cookbook/testing.md) |
| Design decisions and crate boundaries | [Architecture](architecture.md) |
| What works today and what is planned | [Status](https://github.com/vanyastaff/flui#status) and [roadmap](https://github.com/vanyastaff/flui#roadmap) in the repository README; open work in the [tracking epic](https://github.com/vanyastaff/flui/issues/3461) |
| Which platforms have been run, and where FLUI falls short | [Platform status](https://github.com/vanyastaff/flui/blob/main/docs/platform-parity.md) and [gaps](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md) |

The [repository](https://github.com/vanyastaff/flui) contains this book's source. Use the edit
button on a chapter to propose a documentation correction.

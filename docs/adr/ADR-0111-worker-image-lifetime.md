# ADR-0111: Admitted images of application code stay mapped until process exit

- **Status:** Accepted (2026-10-04)
- **Date:** 2026-10-04
- **Related:** [ADR-0394](ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md)
  (the images of an application's code this record keeps mapped);
  [ADR-0311](ADR-0311-development-reload-is-a-hook-the-application-installs.md) §7 (the loader,
  and the scene plugin, whose image is unloaded on reload);
  [ADR-0094](ADR-0094-hot-reload-through-subsecond.md) (the rejected record that first described
  the unload hazard)

## Context

An image of an application's code returns Rust views whose descendants can include
image-defined callbacks, state, destructors and borrowed storage. The host retains those values
in its tree, and consumers can clone them out of the tree. Unmapping an image before its values
are gone leaves those callbacks, vtables and borrowed storage pointing at unmapped code.
A lease covering only the build call cannot protect those descendants: wrapping the image in an
`Arc<DynLib>` would protect the call, but its returned `BoxedView` can contain a
`GestureDetector` callback that is independently cloned out of the tree, and that callback,
image-defined state and borrowed storage would not inherit the wrapper's lease. Bounded
retirement would require a lease-bearing ABI and propagation through every such escaping value;
it remains a possible future design rather than a property of the current loader.

## Decision

Once an image passes symbol admission, its loader reference is retained for the process
lifetime: `image::MappedImage` in `flui-hot-reload` resolves the image's symbols and its code
ranges, then forgets its `DynLib` (`mem::forget`, with this record as its reason). A library
refused before that point is closed as usual. Old addresses, callbacks, vtables and storage stay
mapped even after the hook, configuration or trees are destroyed. The calling conventions still
require the supported matching Rust-ABI development build; mapping retention does not validate
arbitrary signatures.

The process must restart to reclaim image memory. On Windows, retained images can keep old staged
files locked: pruning is best effort and cleanup can finish only after the process exits.
Content-addressed staging uses distinct paths for distinct image bytes. There is no bounded
image-count claim for an indefinitely running reload session. This conservative policy avoids
pervasive descendant lease tracking in the development loader; it does not change scene-plugin
unload obligations, whose scenes borrow their image (`PluginScene`).

## Verification

`each_manifest_maps_an_image_whose_code_its_build_owner_tells_apart`
(`packages/flui-hot-reload/tests/image_hook.rs`) maps successive images and finds the first
image's code still lent once a later one is mapped. No test calls an earlier image's code after
a reload, so the retention itself is held by its site: the `mem::forget` is a clippy
`mem_forget` exception that names this record, and a change that drops the library instead
removes an exception a reader sees.

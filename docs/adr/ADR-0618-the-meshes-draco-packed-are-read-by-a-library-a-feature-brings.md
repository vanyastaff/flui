# ADR-0618: The meshes Draco packed are read by a library a feature brings

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0588](ADR-0588-a-model-keeps-its-nodes-and-an-animation-answers-a-scene-for-each-moment.md)
  (the model a file is read as),
  [ADR-0614](ADR-0614-a-gltf-file-names-the-files-it-needs-and-the-application-brings-them.md) (its files),
  [ADR-0431](ADR-0431-image-loads-wait-for-their-slots-by-viewport-level-and-ktx2-decodes-as-an-encoded-image.md) §4
  (a decoder behind a feature)
- **Sources:** glTF, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `extensions/2.0/Khronos/KHR_draco_mesh_compression/README.md`; `draco-core` 2.7.1,
  `Filyus/draco-rust@b0149d15e6ea7d68a468d89deb1b17ff4c3582bd` `crates/draco-core`; three.js,
  `mrdoob/three.js@33f7dedd58bd75e16e468e7c84cd7fa6a70ee888` `examples/jsm/loaders/GLTFLoader.js`; Bevy,
  `bevyengine/bevy@0438cc105c4d53f3f640a20e9604df241fd52028` `crates/bevy_gltf`

## Context and problem statement

A glTF file may hold the triangles of a primitive as a stream of Google's Draco (`KHR_draco_mesh_compression`), and
a file that requires it cannot be drawn without a decoder. The reader of `flui-painting` is written by hand, with
the unpacking of meshopt in it, which is a few hundred lines. A Draco decoder is a codec of its own: entropy coding,
two ways to walk a surface and a predictor for each kind of attribute. Who decodes, and what does an application
pay that has no such file?

## Decision drivers

- A file is untrusted: a few hundred bytes may claim millions of triangles.
- Real encoders wrote the files, and they are what has to read.
- An application pays in its binary for what it uses.
- An author writes one line for a model, whatever packed it.

## Considered options

1. `draco-core` behind a feature that is off by default.
2. `draco-core` always.
3. A decoder of FLUI's own.
4. A decoder the application hands to the reader.

## Decision

Chosen: option 1. The feature is `draco`, of `flui-painting`, `flui-sdk` and `flui`. With it
`Scene3d::from_glb_bytes`, `Model3d::from_glb_bytes` and `ModelFile3d` read a packed primitive as any other. Without
it a file that requires the extension is refused by its name, `GlbError::UnreadExtension`.

A file that does not require the extension has the same mesh unpacked, and that copy is read, with the feature as
without it. The extension allows a reader that (`README.md`, "Conformance"). So turning the feature on, which any crate
of a program may do, refuses no file that read before, and nothing is decoded that is there unpacked. A stream is read all the same
where such a file has no copy.

A primitive is unpacked before it is read. Each of its packed attributes, and its indices, become an accessor of
their own over the unpacked bytes, so the reader has one way through and an attribute the stream does not have comes
from the file. The accessors of the file are not changed: another primitive may read them unpacked.

The packed mesh says how many vertices there are, and the accessor does not. The extension asks that the two agree,
and files of real encoders do not: Draco splits a vertex at a seam of its attributes, and the count in the file is
often the one before.

The decoder is given the vertices and the triangles the file may still have, and what is left of the 256 MiB all that is
packed in it may unpack to, and refuses a stream past one of them. Everything a stream holds is taken from the 256 MiB,
named by the primitive or not, and once more as an accessor: otherwise a thousand primitives could name one stream and
nothing of it, and pay for nothing.

### Consequences

- Good, because the decoder forbids `unsafe` and has one dependency, `bytemuck`, which the graph has.
- Good, because an application without the feature has none of it. The decoder is 241 KB of a release binary for
  x86-64 Linux that reads one file: 821 KB with it and 581 KB without.
- Bad, because an application that opens files of others has to know of the feature. The error names the extension,
  and its documentation the feature.
- Bad, because a point cloud and a stream older than Draco's bitstream 2.2, which is the one the extension states, are
  refused where the file requires it. Strips of triangles are left out, as unpacked ones are.
- Bad, because a `.gltf` whose copy and stream are in two files asks for both.

### Confirmation

- `scene3d_glb_draco`: `a_box_packed_by_draco_reads_as_a_box`, over a stream Draco itself wrote,
  `a_packed_primitive_has_its_own_attributes_and_those_beside_it`,
  `a_packed_primitive_that_does_not_read_refuses_the_file`,
  `a_file_that_does_not_require_draco_is_read_from_its_unpacked_copy`, `a_small_file_does_not_unpack_without_end`.
- The build without the feature is held by no test: the tests of `flui-painting` turn it on.
- Read once by hand: `Box`, `Avocado`, `CesiumMan`, `CesiumMilkTruck` and `BrainStem` of the sample models of glTF and
  `ferrari.glb` of three.js (338 000 vertices in 0.45 s), and 395 799 reads of the first five with up to three bytes
  of the buffer changed, none of which panicked.

## Pros and cons of the options

### Option 1: `draco-core` behind a feature

- Good, because its tests hold it to the output of Draco itself, and it takes limits from its caller.
- Bad, because it moves fast, with eleven releases in the last three months of 2026.

### Option 2: `draco-core` always

- Good, because every file reads.
- Bad, because every application that reads any model carries the decoder, most of them for files they made
  themselves and packed otherwise or not at all.

### Option 3: a decoder of FLUI's own

- Good, because it would leave the encoder's half and the old layouts out of the source.
- Bad, because it is thousands of lines to keep correct against a codec, for the same bytes.

### Option 4: a decoder the application hands over

- Good, because three.js does so (`GLTFLoader.js:365`), where the decoder is a file of WebAssembly fetched when it is
  needed.
- Bad, because every author writes that line, and gets an error that no decoder was provided (`:2058`) without it.
- Bad, because the meaning of a decoded mesh would be a public interface of its own.

Bevy reads no such file (`crates/bevy_gltf/Cargo.toml`): what brings Draco to it is a crate beside it.

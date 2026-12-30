# ADR-0614: A glTF file names the files it needs, and the application brings them

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Revised:** 2026-12-30: the pictures of a file have a limit together (§2).
- **Related:** [ADR-0588](ADR-0588-a-model-keeps-its-nodes-and-an-animation-answers-a-scene-for-each-moment.md)
  (the model a file is read as)
- **Sources:** glTF, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `specification/2.0/Specification.adoc`; Filament,
  `google/filament@4ba9a34739acd325f3fad13cbd5fde3ca8b33eac` `libs/gltfio`; Bevy,
  `bevyengine/bevy@0438cc105c4d53f3f640a20e9604df241fd52028` `crates/bevy_gltf/src/loader/mod.rs`; three.js,
  `mrdoob/three.js@33f7dedd58bd75e16e468e7c84cd7fa6a70ee888` `src/loaders/LoaderUtils.js`; gltf-rs,
  `gltf-rs/gltf@50d65229477fe5f785c2c90df21eb59c93ea2261` `src/import.rs`

## Context and problem statement

A `.glb` holds everything, and `Model3d::from_glb_bytes` reads it out of one run of bytes. A `.gltf` is JSON that names
its buffers and its pictures by URIs: a file beside it, or the bytes themselves as base64
(`Specification.adoc:507-615`). Blender and most libraries of models write both kinds. `flui-painting` opens no
file and asks no server, and where the files are differs: a folder, the assets of an application, an
archive, a server the web build fetches from. Who gets them, and who judges the names, which come from the file
and may lead anywhere?

## Decision drivers

- `flui-painting` has no input or output, and a build of a view does not wait for one.
- On the web a file arrives later than it is asked for, and the same code reads the model there.
- The names are untrusted text: `../../secret`, `%2e%2e%2f`, `C:\`, `file:` and `https:`.
- What a file will cost is known before it is read, where glTF says so.
- A model with a picture missing is still a model. One with a buffer missing is not.

## Considered options

1. A folder: `from_gltf_path(path)`, which opens the rest.
2. A callback the reader calls with each name.
3. A file that says what it needs and is given it.
4. A map from names to bytes handed over with the file.

## Decision

Chosen: option 3.

### §1 The file is a value between its JSON and its model

`ModelFile3d::try_new(bytes)` parses a `.gltf` or a `.glb`, told apart by the bytes. `needed()` lists the files
beside it that are not brought yet, `bring(path, bytes)` takes one, and `model()` and `scene()` read what
`Model3d::from_glb_bytes` and `Scene3d::from_glb_bytes` do.

```rust
let mut file = ModelFile3d::try_new(bytes)?;
for needed in file.needed() {
    match assets.read(&needed.path) {
        Ok(bytes) => file.bring(&needed.path, bytes)?,
        // A picture: the model is read without it.
        Err(_) if needed.buffer_bytes.is_none() => {}
        Err(error) => return Err(error.into()),
    }
}
let model = file.model()?;
```

The files come in any order, one by one or all at once, from code that waits or from code that does not. Bytes in
a `data:` URL are the file's own, and are not asked for. A buffer that repeats, unpacked, what another holds
packed by meshopt is not asked for either, and neither is a picture no texture names.

### §2 A name is a path under a root, or it is refused

The path `needed()` answers has its escapes read, its names apart by `/`, and no `.` or `..` in it. It is
judged after the escapes are read. A URI with a scheme, a query or a fragment, an absolute one and one that leaves
the root at any point name no file, and neither does a name that one system reads as another: with a `:`, a
control character, a dot or a space at its end, or that of a device of Windows (`NUL`, `com1.png`). So
`root.join(path)` stays under the root on every system, up to the links the root itself holds.

The root is the folder of the file. Where several models share a folder of textures, `../textures/oak.png` is a
valid name and leaves it, so `try_new_in("models/chair", bytes)` says where the file stands under a root the
application chose, and the paths are from that root: `models/textures/oak.png`.

A buffer out of reach refuses the file (`GlbError::UnreachableFile`), since no model can be read without it. A
picture out of reach is left out, as is one that cannot be decoded and one past what the pictures of a file may take
decoded: 2 GiB together, and 1 GiB where a program can address no more than four.

### §3 The size is judged before the bytes are read

`NeededFile3d::buffer_bytes` is what the file says its buffer has, so a caller may refuse it before it asks. A glTF
file and the files brought to it have at most 256 MiB together, the limit a `.glb` has, and more is
`GlbError::TooLarge`. What the buffers state is counted when the file is parsed, so buffers that cannot fit refuse it
then, and a large picture brought first leaves them their room. A file shorter than its buffer is refused where
it is brought, and named.

### §4 A picture may come later

`model()` needs every buffer (`GlbError::MissingFile` names the first that is not there) and no picture. An
application may show the shape first, bring the pictures and read the model again.

### Consequences

- Good, because one piece of code reads a model on the desktop and on the web, and a test hands over bytes.
- Good, because the reader calls no code it does not own, so nothing re-enters it.
- Good, because what is needed can be shown, counted and fetched at the same time.
- Bad, because the loop is the application's to write, for each place it has files in.
- Bad, because the bytes of all the files are held together until the `ModelFile3d` is dropped.
- Bad, because a model read again with its pictures is another model (ADR-0601 §2): a pose of the first does not mix
  with one of the second.
- Bad, because a file called `aux.png`, or with a `:` in its name, is refused on systems that allow it.
- Bad, because a picture out of reach is left out without a word: the model is there without its texture. The
  application that keeps its textures above its models has to say so with `try_new_in`.

### Confirmation

- `scene3d_gltf_files`: `a_model_reads_from_the_files_beside_it`,
  `a_model_waits_for_its_buffers_and_not_for_its_pictures`,
  `a_file_that_does_not_fit_is_refused_and_the_one_before_it_stays`, `a_path_stays_in_the_folder_of_its_file`,
  `what_a_file_holds_as_base64_is_not_asked_for`, `a_container_may_name_files_as_well`,
  `a_file_is_asked_for_once_and_only_where_it_is_read`,
  `buffers_past_the_limit_are_refused_before_one_is_read`, `a_picture_leaves_the_buffers_their_room`,
  `a_model_shares_its_pictures_with_those_beside_its_folder`, `a_picture_named_in_two_ways_is_one`,
  `pictures_past_the_limit_of_a_file_are_left_out`,
  `a_model_in_several_files_moves`, `a_container_read_by_itself_holds_what_its_uris_hold`,
  `json_of_another_version_is_refused`.
- `scene3d_glb_packed`: `a_packed_view_is_read_from_a_file_beside_the_model`.

## Pros and cons of the options

### Option 1: a folder

- Good, because it is one call on a desktop. gltf-rs has it, and joins what the URI says to the folder as it is
  (`import.rs:65`), `..` included.
- Bad, because the web and an application's assets have no folder. Filament had it beside option 3 and has
  deprecated it: "Please manually load bytes" (`src/ResourceLoader.cpp:1013-1014`).

### Option 2: a callback

- Good, because the reader asks for what it meets and nothing more.
- Bad, because the callback has to answer at once, or the reader has to be `async` as Bevy's is
  (`mod.rs:1902-1907`). The first cannot fetch, and the second needs a runtime `flui-painting` has not.
- Bad, because it is code of the application inside the parse, with its panics.

### Option 3: a file that is given what it needs

- Good, because Filament has gone this way: `getResourceUris` (`FilamentAsset.h:161`) and `addResourceData`
  (`ResourceLoader.h:93`). Its names are the URIs as the file has them, escapes and `..` included, a size is not
  told, and a resource nobody names is taken in silence. Here a name is judged once, for every application.
- Good, because three.js lets a URL replace the folder whole (`LoaderUtils.js:44`), which a name under the root cannot.
- Bad, because the file is a type of its own, with a state: what was brought and what was not.

### Option 4: a map handed over with the file

- Good, because it is one call and has no state.
- Bad, because the caller has to know the names before the file is parsed: a second reader of the JSON, or
  every file of the folder.

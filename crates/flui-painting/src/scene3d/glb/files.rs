//! A model in several files: the glTF one, and those beside it that it names.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::Range,
};

use super::{
    super::{model::Model3d, scene::Scene3d},
    GLB_MAGIC, GlbError, MAX_GLB_BYTES,
    animations::read_animations,
    chunks,
    json::{JsonObject, JsonValue, extension, whole_number},
    materials, meshopt, read_model, read_root, reference,
};

/// A glTF file, `.gltf` or `.glb`, that may keep its buffers and its textures in files beside it.
///
/// It opens none of them. [`needed`](Self::needed) says which they are, the application gets them from where it
/// has them, a folder, its assets or a server, and [`bring`](Self::bring)s each. A file that needs none, as one that
/// holds everything as base64, is read at once.
///
/// A model is read without a picture as well, so an application may pass over one it cannot get, which has no
/// [`buffer_bytes`](NeededFile3d::buffer_bytes).
///
/// ```
/// # use flui_painting::scene3d::{GlbError, Model3d, ModelFile3d};
/// # fn load(name: &str) -> Vec<u8> { unreachable!("this file needs none: {name}") }
/// # fn read(bytes: Vec<u8>) -> Result<Model3d, GlbError> {
/// let mut file = ModelFile3d::try_new(bytes)?;
/// for needed in file.needed() {
///     file.bring(&needed.path, load(&needed.path))?;
/// }
/// file.model()
/// # }
/// # assert_eq!(read(b"{}".to_vec()).err(), Some(GlbError::InvalidHeader));
/// ```
///
/// A path it states lies under the folder of the file, or under the root [`try_new_in`](Self::try_new_in) has it stand
/// in. One that leads out is never answered: a buffer there refuses the file, and a picture there is left out. Where the
/// application joins it to a folder of its own disk, a link in that folder may still lead elsewhere.
pub struct ModelFile3d {
    /// The whole container, and nothing for a `.gltf`.
    bytes: Vec<u8>,
    binary: Range<usize>,
    root: JsonObject,
    folder: String,
    beside: BTreeMap<String, FileBeside>,
    /// How many more bytes may be brought. What the buffers state is taken from it at once, so a picture leaves them
    /// their room.
    room: usize,
}

/// A file a [`ModelFile3d`] names and does not have yet.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NeededFile3d {
    /// Its path from the folder of the glTF file, or from the root that is said to hold that folder, with `/` between
    /// the names. It is no URI: a client that asks a
    /// server for it escapes it first.
    pub path: String,
    /// The fewest bytes it has where it holds a buffer, stated before it is read. `None` for a picture, whose
    /// size the glTF file does not say and without which a model is read too.
    pub buffer_bytes: Option<usize>,
}

#[derive(Default)]
struct FileBeside {
    buffer_bytes: Option<usize>,
    bytes: Option<Vec<u8>>,
}

/// Where the bytes of a glTF file are that its JSON only points to.
#[derive(Clone, Copy)]
pub(super) struct Files<'a> {
    /// The binary chunk, empty where there is none.
    binary: &'a [u8],
    /// `None` for a container read by itself.
    beside: Option<&'a BTreeMap<String, FileBeside>>,
    /// Where the file stands, from the root of the paths beside it.
    folder: &'a str,
}

impl ModelFile3d {
    /// The file `bytes` are, told by them and not by a name.
    ///
    /// # Errors
    /// What [`Scene3d::from_glb_bytes`] says of the container, [`GlbError::InvalidHeader`] also for JSON of another
    /// version of glTF, [`GlbError::UnreachableFile`] where a buffer is in no file beside this one, and
    /// [`GlbError::TooLarge`] where the buffers are more than is read.
    pub fn try_new(bytes: Vec<u8>) -> Result<Self, GlbError> {
        Self::try_new_in("", bytes)
    }

    /// The file `bytes` are where it stands in `folder`, a path with `/` from the root an application keeps its models
    /// in. The paths it needs are from that root as well, so a model may share its pictures with those beside its folder:
    /// `../textures/oak.png` in `models/chair` is `models/textures/oak.png`.
    ///
    /// # Errors
    /// As [`try_new`](Self::try_new), for a buffer in no file under that root.
    pub fn try_new_in(folder: &str, bytes: Vec<u8>) -> Result<Self, GlbError> {
        let is_container = bytes.starts_with(&GLB_MAGIC.to_le_bytes());
        let read = bytes.len();
        let (bytes, binary, root) = if is_container {
            let (json, binary) = chunks(&bytes)?;
            let root = read_root(&bytes[json])?;
            (bytes, binary, root)
        } else {
            if read > MAX_GLB_BYTES {
                return Err(GlbError::TooLarge);
            }
            let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            let root = read_root(json)?;
            if !is_second_version(&root) {
                return Err(GlbError::InvalidHeader);
            }
            (Vec::new(), 0..0, root)
        };
        let beside = files_beside(&root, folder)?;
        let mut stated = beside.values().filter_map(|file| file.buffer_bytes);
        let room = stated.try_fold(MAX_GLB_BYTES - read, usize::checked_sub);
        Ok(Self {
            bytes,
            binary,
            root,
            folder: folder.to_owned(),
            room: room.ok_or(GlbError::TooLarge)?,
            beside,
        })
    }

    /// The files it names that are not brought yet, by their paths.
    #[must_use]
    pub fn needed(&self) -> Vec<NeededFile3d> {
        let missing = (self.beside.iter()).filter(|(_, file)| file.bytes.is_none());
        missing
            .map(|(path, file)| NeededFile3d {
                path: path.clone(),
                buffer_bytes: file.buffer_bytes,
            })
            .collect()
    }

    /// Takes the `bytes` of the file at `path`, in place of what was brought for it before.
    ///
    /// # Errors
    /// [`GlbError::WrongFile`] for a path it does not name and for fewer bytes than its buffer has, and
    /// [`GlbError::TooLarge`] where the files have more bytes together than are read. What was brought stays.
    pub fn bring(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), GlbError> {
        let wrong = || GlbError::WrongFile(path.to_owned());
        let file = self.beside.get_mut(path).ok_or_else(wrong)?;
        if file.buffer_bytes.is_some_and(|least| bytes.len() < least) {
            return Err(wrong());
        }
        // A buffer has the room it states before it is brought.
        let before = file.bytes.as_ref().map(Vec::len);
        let before = before.or(file.buffer_bytes).unwrap_or(0);
        let room = (self.room + before).checked_sub(bytes.len());
        self.room = room.ok_or(GlbError::TooLarge)?;
        file.bytes = Some(bytes);
        Ok(())
    }

    /// The model as [`Model3d::from_glb_bytes`] reads it. A picture that was not brought is left out, as one that
    /// cannot be read is.
    ///
    /// # Errors
    /// What [`Model3d::from_glb_bytes`] refuses, and [`GlbError::MissingFile`] where a buffer was not brought.
    pub fn model(&self) -> Result<Model3d, GlbError> {
        read_model(&self.root, self.files()?, read_animations)
    }

    /// The scene as [`Scene3d::from_glb_bytes`] reads it, without the animations.
    ///
    /// # Errors
    /// What [`Scene3d::from_glb_bytes`] refuses, and [`GlbError::MissingFile`] where a buffer was not brought.
    pub fn scene(&self) -> Result<Scene3d, GlbError> {
        let model = read_model(&self.root, self.files()?, |_, _, _| Ok(Vec::new()))?;
        Ok(model.scene())
    }

    fn files(&self) -> Result<Files<'_>, GlbError> {
        let is_missing = |file: &FileBeside| file.buffer_bytes.is_some() && file.bytes.is_none();
        if let Some((path, _)) = self.beside.iter().find(|(_, file)| is_missing(file)) {
            return Err(GlbError::MissingFile(path.clone()));
        }
        Ok(Files {
            binary: &self.bytes[self.binary.clone()],
            beside: Some(&self.beside),
            folder: &self.folder,
        })
    }
}

impl fmt::Debug for ModelFile3d {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelFile3d")
            .field("needed", &self.needed())
            .finish_non_exhaustive()
    }
}

impl<'a> Files<'a> {
    /// Those of a container with the chunk `binary` and nothing beside it.
    pub(super) fn of_container(binary: &'a [u8]) -> Self {
        Self {
            binary,
            beside: None,
            folder: "",
        }
    }

    /// The bytes of each buffer `root` lists, and `None` for one that is not here.
    pub(super) fn buffers(self, root: &JsonObject) -> Vec<Option<Cow<'a, [u8]>>> {
        let list = root.get("buffers").and_then(JsonValue::as_arr);
        let list = list.unwrap_or_default().iter().enumerate();
        let mut buffers: Vec<_> = list
            .map(|(at, item)| match uri(item) {
                Some(uri) => self.named(uri),
                None => (at == 0).then_some(Cow::Borrowed(self.binary)),
            })
            .collect();
        if buffers.is_empty() {
            buffers.push(Some(Cow::Borrowed(self.binary)));
        }
        buffers
    }

    /// The file beside this one `uri` names.
    pub(super) fn path(self, uri: &str) -> Option<String> {
        reference::beside(self.folder, uri)
    }

    /// The bytes of the file at `path`, where it was brought.
    pub(super) fn at(self, path: &str) -> Option<&'a [u8]> {
        self.beside?.get(path)?.bytes.as_deref()
    }

    /// The bytes `uri` holds or names.
    pub(super) fn named(self, uri: &str) -> Option<Cow<'a, [u8]>> {
        if reference::is_embedded(uri) {
            return reference::embedded_bytes(uri).map(Cow::Owned);
        }
        self.at(&self.path(uri)?).map(Cow::Borrowed)
    }
}

/// What a buffer or an image names in place of a part of the binary chunk.
pub(super) fn uri(item: &JsonValue) -> Option<&str> {
    item.as_obj()?.get("uri")?.as_str()
}

/// Whether the `asset` of `root` is of version 2 of glTF. A container says so in its header.
fn is_second_version(root: &JsonObject) -> bool {
    let version = || {
        root.get("asset")?
            .as_obj()?
            .get("version")?
            .as_str()?
            .split_once('.')
    };
    version().is_some_and(|(major, _)| major == "2")
}

/// The files the buffers and the textures of `root` are in.
fn files_beside(root: &JsonObject, folder: &str) -> Result<BTreeMap<String, FileBeside>, GlbError> {
    let list = |name| root.get(name).and_then(JsonValue::as_arr).unwrap_or(&[]);
    let mut beside = BTreeMap::<String, FileBeside>::new();
    for item in list("buffers").iter().filter(|item| !is_fallback(item)) {
        let Some((uri, buffer)) = uri(item).zip(item.as_obj()) else {
            continue;
        };
        if reference::is_embedded(uri) {
            continue;
        }
        let path = reference::beside(folder, uri);
        let path = path.ok_or_else(|| GlbError::UnreachableFile(uri.to_owned()))?;
        let length = whole_number(buffer, "byteLength")?.ok_or(GlbError::MalformedChunk)?;
        let file = beside.entry(path).or_default();
        file.buffer_bytes = file.buffer_bytes.max(Some(length));
    }
    // Each once, however many textures name it: a URI may be as long as the file.
    let pictures = list("textures").iter().filter_map(materials::source);
    let pictures: BTreeSet<_> = pictures.collect();
    let images = list("images").iter().enumerate();
    for (_, image) in images.filter(|(at, _)| pictures.contains(at)) {
        let uri = uri(image).filter(|uri| !reference::is_embedded(uri));
        if let Some(path) = uri.and_then(|uri| reference::beside(folder, uri)) {
            beside.entry(path).or_default();
        }
    }
    Ok(beside)
}

/// Whether the buffer `item` only repeats, unpacked, what another holds packed by meshopt. It is not asked for,
/// since the packed one is read.
fn is_fallback(item: &JsonValue) -> bool {
    let states = |name| {
        let stated = extension(item.as_obj()?, name)?;
        stated.get("fallback")?.as_bool()
    };
    meshopt::EXTENSIONS
        .iter()
        .any(|name| states(name) == Some(true))
}

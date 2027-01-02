//! The triangles of a primitive packed by Draco, as [`KHR_draco_mesh_compression`][khr] says. `draco-core` unpacks
//! them (ADR-0618), and the feature `draco` brings it.
//!
//! [khr]: https://github.com/KhronosGroup/glTF/blob/748284ce8a88a147e7369ac404963d561a80b44f/extensions/2.0/Khronos/KHR_draco_mesh_compression/README.md

use draco_core::{DataType, DecodeLimits, Mesh, MeshDecoder, PointAttribute};

use super::{
    GlbError,
    buffers::{
        BYTE, Buffers, FLOAT, SHORT, UNSIGNED_BYTE, UNSIGNED_INT, UNSIGNED_SHORT, UnpackedElements,
    },
    json::{JsonObject, JsonValue, extension, whole_number},
};

pub(super) const EXTENSION: &str = "KHR_draco_mesh_compression";

/// The most vertices and indices a primitive may still have.
pub(super) struct Room {
    pub(super) vertices: usize,
    pub(super) indices: usize,
}

/// `primitive` with its indices and the attributes it has packed in accessors of `buffers` over what they unpack to,
/// and `None` for one that packs nothing or holds the same unpacked, where the file does not require the extension.
///
/// A packed mesh may have more vertices than the accessors of the file state: Draco splits one at a seam of its
/// attributes. So the count, the parts of a vector and the type of a number are those of the packed mesh, and only
/// whether a whole number is a share of the largest is what the accessor says.
pub(super) fn unpack(
    primitive: &JsonObject,
    buffers: &mut Buffers<'_>,
    room: &Room,
    is_required: bool,
) -> Result<Option<JsonObject>, GlbError> {
    let Some(stated) = extension(primitive, EXTENSION) else {
        return Ok(None);
    };
    let named = |object: &JsonObject| {
        let attributes = object.get("attributes").and_then(JsonValue::as_obj);
        attributes.cloned().ok_or(GlbError::InvalidAccessor)
    };
    let (packed, mut attributes) = (named(stated)?, named(primitive)?);
    let copies =
        (attributes.iter()).filter_map(|(name, at)| packed.contains_key(name).then_some(at));
    let mut copies = copies.chain(primitive.get("indices"));
    if !is_required && copies.all(|at| at.as_usize().is_some_and(|at| buffers.holds(at))) {
        return Ok(None);
    }

    // One past those of the file would mean one of what is unpacked here.
    let targets = primitive.get("targets").and_then(JsonValue::as_arr);
    let targets = targets.unwrap_or_default().iter();
    let moved = targets
        .filter_map(JsonValue::as_obj)
        .flat_map(JsonObject::values);
    let [_, accessors] = buffers.held();
    let mut named_by_file = attributes.values().chain(moved);
    if named_by_file.any(|at| at.as_usize().is_none_or(|at| at >= accessors)) {
        return Err(GlbError::InvalidAccessor);
    }

    let view = whole_number(stated, "bufferView")?.and_then(|view| buffers.view(view));
    let limits = DecodeLimits::default()
        .with_max_points(room.vertices as u64)
        .with_max_faces((room.indices / 3) as u64)
        .with_max_decoded_bytes(buffers.unpacked_room() as u64);
    let mesh = view.and_then(|stream| MeshDecoder::new().decode_bytes(stream, limits).ok());
    let mesh = mesh.ok_or(GlbError::InvalidAccessor)?;
    // The work was for all it holds, and as many primitives may name one stream and nothing of it.
    let all = (0..mesh.num_attributes()).map(|at| vertex_bytes(mesh.attribute(at)));
    buffers.take_room(all.sum::<usize>().checked_mul(mesh.num_points()))?;

    for (name, accessor) in &mut attributes {
        // One of an application's own is read by none here.
        let Some(id) = packed.get(name).filter(|_| !name.starts_with('_')) else {
            continue;
        };
        let id = id.as_u32().ok_or(GlbError::InvalidAccessor)?;
        let attribute = mesh.attribute_by_unique_id(id);
        let elements = attribute.and_then(|attribute| elements(&mesh, attribute));
        let normalized = accessor
            .as_usize()
            .is_some_and(|at| buffers.is_normalized(at));
        let elements = elements.ok_or(GlbError::InvalidAccessor)?;
        *accessor = JsonValue::Num(buffers.add(elements, normalized)? as f64);
    }
    let corners = mesh.faces().iter().flatten();
    let indices = UnpackedElements {
        bytes: corners.flat_map(|point| point.0.to_le_bytes()).collect(),
        component_type: UNSIGNED_INT,
        components: 1,
        count: 3 * mesh.num_faces(),
    };
    let indices = JsonValue::Num(buffers.add(indices, false)? as f64);

    let mut primitive = primitive.clone();
    primitive.insert("attributes".to_owned(), JsonValue::Obj(attributes));
    primitive.insert("indices".to_owned(), indices);
    Ok(Some(primitive))
}

/// The values of `attribute` for each vertex of `mesh`, and `None` for numbers no accessor has.
fn elements(mesh: &Mesh, attribute: &PointAttribute) -> Option<UnpackedElements> {
    let component_type = match attribute.data_type() {
        DataType::Int8 => BYTE,
        DataType::Uint8 => UNSIGNED_BYTE,
        DataType::Int16 => SHORT,
        DataType::Uint16 => UNSIGNED_SHORT,
        DataType::Uint32 => UNSIGNED_INT,
        DataType::Float32 => FLOAT,
        _ => return None,
    };
    Some(UnpackedElements {
        bytes: attribute.read_packed_bytes(mesh.num_points()).ok()?,
        component_type,
        components: usize::from(attribute.num_components()),
        count: mesh.num_points(),
    })
}

/// How many bytes each vertex has of `attribute`.
fn vertex_bytes(attribute: &PointAttribute) -> usize {
    usize::from(attribute.num_components()) * attribute.data_type().byte_length()
}

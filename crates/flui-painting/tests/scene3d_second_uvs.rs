//! The second set of texture coordinates of a mesh, and the maps a material reads there (ADR-0611).

use flui_painting::scene3d::{
    MaterialMap, MaterialMaps, Mesh3d, MeshError, PbrMaterial, VertexColor3d,
};

/// A mesh with a second set is another mesh than without, or with another one, and keeps it as it takes on more.
///
/// Red-check: the second set is left out of what tells two meshes apart
/// ```diff
/// src/scene3d/mesh.rs
/// -                && self.second_uvs() == other.second_uvs())
/// +                && self.second_uvs().is_some() == other.second_uvs().is_some())
/// ```
///
/// Red-check: the second set is left out of the hash of a mesh
/// ```diff
/// src/scene3d/mesh.rs
/// -            self.second_uvs.as_ref().map(SecondUvs::content_hash),
/// +            self.second_uvs.as_ref().map(|_| 1),
/// ```
///
/// Red-check: a coordinate that is no number is taken
/// ```diff
/// src/scene3d/second_uvs.rs
/// -        if !uvs.as_flattened().iter().all(|part| part.is_finite()) {
/// +        if false {
/// ```
#[test]
fn second_coordinates_are_a_part_of_a_mesh() {
    let quad = Mesh3d::quad(1.0, 1.0);
    let of = |last: f32| {
        let uvs = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, last]];
        quad.clone().with_second_uvs(uvs)
    };
    let one = of(1.0).expect("four pairs");
    assert_eq!(quad.second_uvs(), None);
    assert_eq!(one.second_uvs().map(|uvs| uvs[3]), Some([0.0, 1.0]));
    assert_eq!(one.vertices(), quad.vertices());
    let (same, other) = (of(1.0).expect("four"), of(0.5).expect("four"));
    assert!(one == same && one != other && one != quad);
    let hashes = [&one, &same, &other, &quad].map(Mesh3d::content_hash);
    assert!(hashes[0] == hashes[1] && hashes[0] != hashes[2] && hashes[0] != hashes[3]);

    let colored = (one.clone()).with_colors(vec![VertexColor3d::WHITE; 4]);
    assert_eq!(colored.expect("four").second_uvs(), one.second_uvs());

    assert_eq!(
        quad.clone().with_second_uvs(vec![[0.0; 2]; 3]).err(),
        Some(MeshError::UvCount {
            uvs: 3,
            vertices: 4
        })
    );
    assert_eq!(of(f32::NAN).err(), Some(MeshError::NonFiniteAttribute));
}

/// A material names some of its maps, each apart from the others.
#[test]
fn a_material_names_the_maps_read_at_the_second_coordinates() {
    let all = [
        MaterialMap::MetallicRoughness,
        MaterialMap::Normal,
        MaterialMap::Emissive,
        MaterialMap::Occlusion,
    ];
    assert!(PbrMaterial::default().second_uvs.is_empty());
    for map in all {
        let named = PbrMaterial::default().at_second_uvs([map]).second_uvs;
        assert_eq!(
            all.map(|other| named.contains(other)),
            all.map(|other| other == map)
        );
        assert_eq!(named, MaterialMaps::default().with(map));
    }
    let two = PbrMaterial::default()
        .at_second_uvs([all[1], all[3], all[1]])
        .second_uvs;
    assert_eq!(all.map(|map| two.contains(map)), [false, true, false, true]);
}

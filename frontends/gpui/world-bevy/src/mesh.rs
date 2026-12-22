//! GLB ingestion: flattens the default glTF scene into one triangle mesh.
//!
//! Only self-contained GLB files are accepted. Buffers must live in the GLB
//! binary chunk; any URI (external file or data URI) is rejected. Every
//! accessor is bounds-checked before it is read, and input and output sizes
//! are capped, so hostile files fail with an error instead of a panic or a
//! large allocation.

use gltf::Gltf;
use gltf::accessor::{DataType, Dimensions};
use gltf::buffer::Source;
use gltf::mesh::{Mode, Semantic};

/// Largest GLB file accepted.
pub const MAX_INPUT_BYTES: usize = 64 << 20;
/// Most vertices in a decoded mesh, across all node instances.
pub const MAX_VERTICES: usize = 1 << 20;
/// Most indices in a decoded mesh (one million triangles).
pub const MAX_INDICES: usize = 3 << 20;
/// Most nodes a GLB may declare.
pub const MAX_NODES: usize = 4096;

/// Triangle list in scene space: three indices per triangle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    /// Per-vertex sRGB RGBA8 colors matching `positions`. Empty for meshes
    /// without vertex colors (such as legacy GLB assets).
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
struct Limits {
    input_bytes: usize,
    vertices: usize,
    indices: usize,
    nodes: usize,
}

const LIMITS: Limits = Limits {
    input_bytes: MAX_INPUT_BYTES,
    vertices: MAX_VERTICES,
    indices: MAX_INDICES,
    nodes: MAX_NODES,
};

/// Column-major 4x4 matrix, as glTF stores it: `m[column][row]`.
type Mat4 = [[f32; 4]; 4];

const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Decodes a GLB into one mesh with every node transform applied.
///
/// Uses the default scene, or the first scene when none is marked default.
/// Each node that references a mesh adds its own transformed copy.
pub fn decode(bytes: &[u8]) -> Result<Mesh, String> {
    decode_with(bytes, LIMITS)
}

/// Decodes a binary vertex-colored triangle mesh.
///
/// Format (all integers and floats little-endian):
/// - `u32` vertex count, `u32` index count
/// - `vertex_count` vertices, each `[f32; 3]` position + `[u8; 4]` sRGB opaque RGBA
/// - `index_count` `u32` triangle indices (`index_count % 3 == 0`)
pub fn decode_colored(bytes: &[u8]) -> Result<Mesh, String> {
    decode_colored_with(bytes, LIMITS)
}

fn decode_colored_with(bytes: &[u8], limits: Limits) -> Result<Mesh, String> {
    const HEADER_BYTES: usize = 8;
    const VERTEX_BYTES: usize = 16;
    const INDEX_BYTES: usize = 4;

    if bytes.len() > limits.input_bytes {
        return Err(format!(
            "colored mesh is {} bytes; the limit is {}",
            bytes.len(),
            limits.input_bytes
        ));
    }
    if bytes.len() < HEADER_BYTES {
        return Err(format!(
            "colored mesh header is truncated: {} bytes (need at least {HEADER_BYTES})",
            bytes.len()
        ));
    }

    let vertex_count = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let index_count = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;

    if vertex_count > limits.vertices {
        return Err(format!(
            "colored mesh needs {vertex_count} vertices; the limit is {}",
            limits.vertices
        ));
    }
    if index_count > limits.indices {
        return Err(format!(
            "colored mesh needs {index_count} indices; the limit is {}",
            limits.indices
        ));
    }
    if index_count % 3 != 0 {
        return Err(format!(
            "{index_count} indices is not a whole number of triangles"
        ));
    }

    let vertices_bytes = vertex_count
        .checked_mul(VERTEX_BYTES)
        .ok_or("colored mesh vertex byte length overflows")?;
    let indices_bytes = index_count
        .checked_mul(INDEX_BYTES)
        .ok_or("colored mesh index byte length overflows")?;
    let expected_len = HEADER_BYTES
        .checked_add(vertices_bytes)
        .and_then(|n| n.checked_add(indices_bytes))
        .ok_or("colored mesh byte length overflows")?;
    if bytes.len() != expected_len {
        return Err(format!(
            "colored mesh is {} bytes; expected {expected_len} for {vertex_count} vertices and {index_count} indices",
            bytes.len()
        ));
    }

    let vertices_end = HEADER_BYTES + vertices_bytes;
    let mut positions = Vec::with_capacity(vertex_count);
    let mut colors = Vec::with_capacity(vertex_count);
    for (i, chunk) in bytes[HEADER_BYTES..vertices_end]
        .chunks_exact(VERTEX_BYTES)
        .enumerate()
    {
        let position = [
            f32::from_le_bytes(chunk[0..4].try_into().unwrap()),
            f32::from_le_bytes(chunk[4..8].try_into().unwrap()),
            f32::from_le_bytes(chunk[8..12].try_into().unwrap()),
        ];
        if !position.iter().all(|v| v.is_finite()) {
            return Err(format!("vertex {i} position is not finite"));
        }
        positions.push(position);
        colors.push([chunk[12], chunk[13], chunk[14], chunk[15]]);
    }

    let mut indices = Vec::with_capacity(index_count);
    for chunk in bytes[vertices_end..].chunks_exact(INDEX_BYTES) {
        let index = u32::from_le_bytes(chunk.try_into().unwrap());
        if (index as usize) >= vertex_count {
            return Err(format!(
                "index {index} is out of range for {vertex_count} vertices"
            ));
        }
        indices.push(index);
    }

    Ok(Mesh {
        positions,
        colors,
        indices,
    })
}

fn decode_with(bytes: &[u8], limits: Limits) -> Result<Mesh, String> {
    if bytes.len() > limits.input_bytes {
        return Err(format!(
            "GLB is {} bytes; the limit is {}",
            bytes.len(),
            limits.input_bytes
        ));
    }
    if !bytes.starts_with(b"glTF") {
        return Err("not a binary glTF (GLB) file".into());
    }
    let gltf = Gltf::from_slice(bytes).map_err(|error| format!("invalid GLB: {error}"))?;
    let blob = gltf.blob.as_deref();

    for buffer in gltf.buffers() {
        if let Source::Uri(_) = buffer.source() {
            return Err(format!(
                "buffer {} uses a URI; only the GLB binary chunk is supported",
                buffer.index()
            ));
        }
    }

    if gltf
        .images()
        .any(|image| matches!(image.source(), gltf::image::Source::Uri { .. }))
    {
        return Err("external images are not supported in world GLBs".into());
    }

    let node_count = gltf.nodes().count();
    if node_count > limits.nodes {
        return Err(format!(
            "GLB has {node_count} nodes; the limit is {}",
            limits.nodes
        ));
    }

    let scene = gltf
        .default_scene()
        .or_else(|| gltf.scenes().next())
        .ok_or("GLB has no scene")?;

    let mut mesh = Mesh::default();
    // glTF nodes form strict trees. A second visit means a cycle or a child
    // shared by two parents; both are invalid and could explode the output.
    let mut visited = vec![false; node_count];
    let mut stack: Vec<(gltf::Node<'_>, Mat4)> =
        scene.nodes().map(|node| (node, IDENTITY)).collect();
    stack.reverse();

    while let Some((node, parent)) = stack.pop() {
        let index = node.index();
        let seen = visited
            .get_mut(index)
            .ok_or_else(|| format!("node {index} is out of range"))?;
        if std::mem::replace(seen, true) {
            return Err(format!(
                "node {index} is reached twice (cycle or shared child)"
            ));
        }

        let world = mul(&parent, &node.transform().matrix());
        if let Some(node_mesh) = node.mesh() {
            for primitive in node_mesh.primitives() {
                append_primitive(&mut mesh, &primitive, &world, blob, limits).map_err(|error| {
                    format!(
                        "node {index}, mesh {}, primitive {}: {error}",
                        node_mesh.index(),
                        primitive.index()
                    )
                })?;
            }
        }

        let children: Vec<_> = node.children().collect();
        stack.extend(children.into_iter().rev().map(|child| (child, world)));
    }

    Ok(mesh)
}

fn append_primitive(
    mesh: &mut Mesh,
    primitive: &gltf::Primitive<'_>,
    world: &Mat4,
    blob: Option<&[u8]>,
    limits: Limits,
) -> Result<(), String> {
    if primitive.mode() != Mode::Triangles {
        return Err(format!(
            "mode {:?} is unsupported; only triangles are",
            primitive.mode()
        ));
    }

    let positions = primitive
        .get(&Semantic::Positions)
        .ok_or("missing POSITION")?;
    check_accessor(
        &positions,
        blob,
        &[DataType::F32],
        Dimensions::Vec3,
        "POSITION",
    )?;
    let vertex_count = positions.count();

    let indices = primitive.indices();
    if let Some(accessor) = &indices {
        check_accessor(
            accessor,
            blob,
            &[DataType::U8, DataType::U16, DataType::U32],
            Dimensions::Scalar,
            "indices",
        )?;
    }
    let index_count = indices
        .as_ref()
        .map_or(vertex_count, |accessor| accessor.count());
    if index_count % 3 != 0 {
        return Err(format!(
            "{index_count} indices is not a whole number of triangles"
        ));
    }

    let total_vertices = mesh.positions.len() + vertex_count;
    if total_vertices > limits.vertices {
        return Err(format!(
            "mesh needs {total_vertices} vertices; the limit is {}",
            limits.vertices
        ));
    }
    let total_indices = mesh.indices.len() + index_count;
    if total_indices > limits.indices {
        return Err(format!(
            "mesh needs {total_indices} indices; the limit is {}",
            limits.indices
        ));
    }
    let base = u32::try_from(mesh.positions.len()).map_err(|_| "vertex count overflow")?;

    let reader = primitive.reader(|buffer| match buffer.source() {
        Source::Bin => blob,
        Source::Uri(_) => None,
    });

    let first_vertex = mesh.positions.len();
    mesh.positions.reserve(vertex_count);
    for position in reader
        .read_positions()
        .ok_or("POSITION data is unreadable")?
    {
        let point = transform_point(world, position);
        if !point.iter().all(|value| value.is_finite()) {
            return Err("transformed position is not finite".into());
        }
        mesh.positions.push(point);
    }
    if mesh.positions.len() - first_vertex != vertex_count {
        return Err("POSITION data is shorter than its accessor".into());
    }

    let first_index = mesh.indices.len();
    mesh.indices.reserve(index_count);
    match (&indices, reader.read_indices()) {
        (Some(_), Some(read)) => {
            for index in read.into_u32() {
                if index as usize >= vertex_count {
                    return Err(format!(
                        "index {index} is out of range for {vertex_count} vertices"
                    ));
                }
                mesh.indices.push(base + index);
            }
        }
        (Some(_), None) => return Err("index data is unreadable".into()),
        (None, _) => mesh.indices.extend(base..base + vertex_count as u32),
    }
    if mesh.indices.len() - first_index != index_count {
        return Err("index data is shorter than its accessor".into());
    }

    // A mirroring transform turns triangles inside out; restore the winding.
    if determinant3(world) < 0.0 {
        for triangle in mesh.indices[first_index..].chunks_exact_mut(3) {
            triangle.swap(1, 2);
        }
    }
    Ok(())
}

/// Rejects accessors the reader could not read fully from the binary chunk.
fn check_accessor(
    accessor: &gltf::Accessor<'_>,
    blob: Option<&[u8]>,
    data_types: &[DataType],
    dimensions: Dimensions,
    label: &str,
) -> Result<(), String> {
    let index = accessor.index();
    if accessor.sparse().is_some() {
        return Err(format!("{label} accessor {index} is sparse; unsupported"));
    }
    if !data_types.contains(&accessor.data_type())
        || accessor.dimensions() != dimensions
        || accessor.normalized()
    {
        return Err(format!(
            "{label} accessor {index} has unsupported type {:?} {:?}",
            accessor.dimensions(),
            accessor.data_type()
        ));
    }
    let count = accessor.count();
    if count == 0 {
        return Err(format!("{label} accessor {index} is empty"));
    }
    let view = accessor
        .view()
        .ok_or_else(|| format!("{label} accessor {index} has no buffer view"))?;
    let element = accessor.size();
    let stride = view.stride().unwrap_or(element);
    if stride < element {
        return Err(format!(
            "{label} accessor {index} stride {stride} is below its element size {element}"
        ));
    }
    let span = stride
        .checked_mul(count - 1)
        .and_then(|bytes| bytes.checked_add(element))
        .and_then(|bytes| bytes.checked_add(accessor.offset()))
        .ok_or_else(|| format!("{label} accessor {index} size overflows"))?;
    if span > view.length() {
        return Err(format!(
            "{label} accessor {index} reads past buffer view {}",
            view.index()
        ));
    }
    let buffer = view.buffer();
    let view_end = view
        .offset()
        .checked_add(view.length())
        .ok_or_else(|| format!("buffer view {} size overflows", view.index()))?;
    if view_end > buffer.length() {
        return Err(format!(
            "buffer view {} reads past buffer {}",
            view.index(),
            buffer.index()
        ));
    }
    let data = match buffer.source() {
        Source::Bin => blob.ok_or("GLB has no binary chunk")?,
        Source::Uri(_) => return Err(format!("buffer {} uses a URI", buffer.index())),
    };
    if buffer.length() > data.len() {
        return Err(format!(
            "buffer {} declares {} bytes but the binary chunk has {}",
            buffer.index(),
            buffer.length(),
            data.len()
        ));
    }
    Ok(())
}

fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for (column, out_column) in out.iter_mut().enumerate() {
        for (row, value) in out_column.iter_mut().enumerate() {
            *value = (0..4).map(|k| a[k][row] * b[column][k]).sum();
        }
    }
    out
}

fn transform_point(m: &Mat4, [x, y, z]: [f32; 3]) -> [f32; 3] {
    let row = |r: usize| m[0][r] * x + m[1][r] * y + m[2][r] * z + m[3][r];
    [row(0), row(1), row(2)]
}

/// Determinant of the upper-left 3x3 block: `c0 · (c1 × c2)`.
fn determinant3(m: &Mat4) -> f32 {
    let (c0, c1, c2) = (m[0], m[1], m[2]);
    c0[0] * (c1[1] * c2[2] - c1[2] * c2[1]) - c0[1] * (c1[0] * c2[2] - c1[2] * c2[0])
        + c0[2] * (c1[0] * c2[1] - c1[1] * c2[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRIANGLE: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

    /// Wraps a JSON chunk and a binary chunk in a GLB container.
    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json = json.as_bytes().to_vec();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut bin = bin.to_vec();
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let total = 12 + 8 + json.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        out.extend_from_slice(&json);
        if !bin.is_empty() {
            out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
            out.extend_from_slice(&bin);
        }
        out
    }

    /// One mesh with one primitive; `nodes` and `roots` are JSON arrays.
    fn mesh_json(
        positions: &[[f32; 3]],
        indices: Option<&[u16]>,
        mode: u32,
        nodes: &str,
        roots: &str,
    ) -> (String, Vec<u8>) {
        let mut bin = Vec::new();
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for position in positions {
            for axis in 0..3 {
                bin.extend_from_slice(&position[axis].to_le_bytes());
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }
        let position_bytes = bin.len();
        let mut views = format!(r#"{{"buffer":0,"byteOffset":0,"byteLength":{position_bytes}}}"#);
        let mut accessors = format!(
            r#"{{"bufferView":0,"componentType":5126,"count":{},"type":"VEC3","min":[{},{},{}],"max":[{},{},{}]}}"#,
            positions.len(),
            min[0],
            min[1],
            min[2],
            max[0],
            max[1],
            max[2]
        );
        let mut index_attribute = String::new();
        if let Some(indices) = indices {
            for index in indices {
                bin.extend_from_slice(&index.to_le_bytes());
            }
            views.push_str(&format!(
                r#",{{"buffer":0,"byteOffset":{position_bytes},"byteLength":{}}}"#,
                indices.len() * 2
            ));
            accessors.push_str(&format!(
                r#",{{"bufferView":1,"componentType":5123,"count":{},"type":"SCALAR"}}"#,
                indices.len()
            ));
            index_attribute = r#","indices":1"#.into();
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":{roots}}}],"nodes":{nodes},"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}{index_attribute},"mode":{mode}}}]}}],"buffers":[{{"byteLength":{}}}],"bufferViews":[{views}],"accessors":[{accessors}]}}"#,
            bin.len()
        );
        (json, bin)
    }

    fn triangle(nodes: &str, roots: &str) -> Vec<u8> {
        let (json, bin) = mesh_json(&TRIANGLE, Some(&[0, 1, 2]), 4, nodes, roots);
        glb(&json, &bin)
    }

    #[test]
    fn decodes_indexed_triangle_with_node_translation() {
        let mesh = decode(&triangle(r#"[{"mesh":0,"translation":[1,2,3]}]"#, "[0]")).unwrap();
        assert_eq!(
            mesh,
            Mesh {
                positions: vec![[1.0, 2.0, 3.0], [2.0, 2.0, 3.0], [1.0, 3.0, 3.0]],
                colors: Vec::new(),
                indices: vec![0, 1, 2],
            }
        );
    }

    #[test]
    fn flattens_nested_nodes_and_mesh_instances() {
        let nodes =
            r#"[{"children":[1],"scale":[2,2,2]},{"mesh":0,"translation":[1,0,0]},{"mesh":0}]"#;
        let mesh = decode(&triangle(nodes, "[0,2]")).unwrap();
        assert_eq!(
            mesh.positions,
            vec![
                [2.0, 0.0, 0.0],
                [4.0, 0.0, 0.0],
                [2.0, 2.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
            ]
        );
        assert_eq!(mesh.indices, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn non_indexed_triangles_use_vertex_order() {
        let (json, bin) = mesh_json(&TRIANGLE, None, 4, r#"[{"mesh":0}]"#, "[0]");
        let mesh = decode(&glb(&json, &bin)).unwrap();
        assert_eq!(mesh.positions, TRIANGLE.to_vec());
        assert_eq!(mesh.indices, vec![0, 1, 2]);
    }

    #[test]
    fn mirrored_transform_flips_winding() {
        let mesh = decode(&triangle(r#"[{"mesh":0,"scale":[-1,1,1]}]"#, "[0]")).unwrap();
        assert_eq!(mesh.positions[1], [-1.0, 0.0, 0.0]);
        assert_eq!(mesh.indices, vec![0, 2, 1]);
    }

    #[test]
    fn mesh_less_scene_decodes_empty() {
        let mesh = decode(&triangle(r#"[{}]"#, "[0]")).unwrap();
        assert_eq!(mesh, Mesh::default());
    }

    #[test]
    fn rejects_non_glb_input() {
        assert!(decode(b"").is_err());
        assert!(decode(br#"{"asset":{"version":"2.0"}}"#).is_err());
        assert!(decode(b"glTF\x02\0\0\0").is_err());
    }

    #[test]
    fn rejects_buffer_uris() {
        let (json, bin) = mesh_json(&TRIANGLE, Some(&[0, 1, 2]), 4, r#"[{"mesh":0}]"#, "[0]");
        for uri in ["mesh.bin", "data:application/octet-stream;base64,AAAA"] {
            let json = json.replace(
                r#""buffers":[{"#,
                &format!(r#""buffers":[{{"uri":"{uri}","#),
            );
            assert!(decode(&glb(&json, &bin)).is_err(), "{uri}");
        }
    }

    #[test]
    fn rejects_external_images_even_if_no_material_references_them() {
        let (json, bin) = mesh_json(&TRIANGLE, Some(&[0, 1, 2]), 4, r#"[{"mesh":0}]"#, "[0]");
        let json = json.replacen('{', r#"{"images":[{"uri":"../wall.png"}],"#, 1);
        assert!(
            decode(&glb(&json, &bin))
                .unwrap_err()
                .contains("external images")
        );
    }

    #[test]
    fn rejects_unsupported_primitive_modes() {
        for mode in [0, 1, 2, 3, 5, 6] {
            let (json, bin) =
                mesh_json(&TRIANGLE, Some(&[0, 1, 2]), mode, r#"[{"mesh":0}]"#, "[0]");
            assert!(decode(&glb(&json, &bin)).is_err(), "mode {mode}");
        }
    }

    #[test]
    fn rejects_malformed_geometry() {
        let roots = "[0]";
        let nodes = r#"[{"mesh":0}]"#;

        let (json, bin) = mesh_json(&TRIANGLE, Some(&[0, 1, 3]), 4, nodes, roots);
        let error = decode(&glb(&json, &bin)).unwrap_err();
        assert!(error.contains("out of range"), "{error}");

        let (json, bin) = mesh_json(&TRIANGLE, Some(&[0, 1, 2, 0]), 4, nodes, roots);
        assert!(decode(&glb(&json, &bin)).is_err());

        let (json, bin) = mesh_json(&TRIANGLE, Some(&[0, 1, 2]), 4, nodes, roots);
        let past_view = json.replace(r#""count":3,"type":"VEC3""#, r#""count":4,"type":"VEC3""#);
        assert!(decode(&glb(&past_view, &bin)).is_err());

        let (json, bin) = mesh_json(&TRIANGLE, Some(&[0, 1, 2]), 4, nodes, roots);
        assert!(decode(&glb(&json, &bin[..24])).is_err());

        let (json, _) = mesh_json(&TRIANGLE, Some(&[0, 1, 2]), 4, nodes, roots);
        assert!(decode(&glb(&json, &[])).is_err());
    }

    #[test]
    fn rejects_cycles_and_shared_children() {
        let cycle = triangle(r#"[{"children":[1]},{"children":[0],"mesh":0}]"#, "[0]");
        assert!(decode(&cycle).is_err());

        let shared = triangle(r#"[{"children":[2]},{"children":[2]},{"mesh":0}]"#, "[0,1]");
        assert!(decode(&shared).is_err());

        let repeated_root = triangle(r#"[{"mesh":0}]"#, "[0,0]");
        assert!(decode(&repeated_root).is_err());
    }

    #[test]
    fn enforces_input_and_output_limits() {
        let bytes = triangle(r#"[{"mesh":0},{"mesh":0}]"#, "[0,1]");
        assert_eq!(decode(&bytes).unwrap().positions.len(), 6);

        let tight = |limits: Limits| decode_with(&bytes, limits).is_err();
        assert!(tight(Limits {
            input_bytes: bytes.len() - 1,
            ..LIMITS
        }));
        assert!(tight(Limits {
            vertices: 5,
            ..LIMITS
        }));
        assert!(tight(Limits {
            indices: 5,
            ..LIMITS
        }));
        assert!(tight(Limits { nodes: 1, ..LIMITS }));
    }

    fn encode_colored(positions: &[[f32; 3]], colors: &[[u8; 4]], indices: &[u32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + positions.len() * 16 + indices.len() * 4);
        out.extend_from_slice(&(positions.len() as u32).to_le_bytes());
        out.extend_from_slice(&(indices.len() as u32).to_le_bytes());
        for (pos, rgba) in positions.iter().zip(colors) {
            for axis in pos {
                out.extend_from_slice(&axis.to_le_bytes());
            }
            out.extend_from_slice(rgba);
        }
        for idx in indices {
            out.extend_from_slice(&idx.to_le_bytes());
        }
        out
    }

    #[test]
    fn decodes_colored_mesh_positions_colors_and_indices() {
        let positions = [
            [-1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 2.0, 0.0],
            [-1.0, 2.0, 0.0],
        ];
        let colors = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [128, 64, 200, 255],
        ];
        let indices = [0, 1, 2, 0, 2, 3];
        let bytes = encode_colored(&positions, &colors, &indices);
        assert_eq!(
            decode_colored(&bytes).unwrap(),
            Mesh {
                positions: positions.to_vec(),
                colors: colors.to_vec(),
                indices: indices.to_vec(),
            }
        );
        assert_eq!(decode_colored(&[0u8; 8]).unwrap(), Mesh::default());
    }

    #[test]
    fn decode_colored_rejects_malformed_input_and_enforces_limits() {
        let colors = [[200, 100, 50, 255]; 3];
        let valid = encode_colored(&TRIANGLE, &colors, &[0, 1, 2]);

        // Truncated header, truncated body, and trailing bytes.
        assert!(decode_colored(&[]).is_err());
        assert!(decode_colored(&[0u8; 7]).is_err());
        assert!(decode_colored(&valid[..valid.len() - 1]).is_err());
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(decode_colored(&trailing).is_err());

        // Non-finite positions.
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut pos = TRIANGLE;
            pos[1][2] = bad;
            assert!(decode_colored(&encode_colored(&pos, &colors, &[0, 1, 2])).is_err());
        }

        // Index count not divisible by 3, and out-of-range indices.
        assert!(decode_colored(&encode_colored(&TRIANGLE, &colors, &[0, 1, 2, 0])).is_err());
        let err = decode_colored(&encode_colored(&TRIANGLE, &colors, &[0, 1, 3])).unwrap_err();
        assert!(err.contains("out of range"), "{err}");

        // Overflowing counts in header.
        let mut overflow = [0u8; 8];
        overflow[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_colored(&overflow).is_err());

        // Limits enforced.
        let tight = |limits: Limits| decode_colored_with(&valid, limits).is_err();
        assert!(tight(Limits {
            input_bytes: valid.len() - 1,
            ..LIMITS
        }));
        assert!(tight(Limits {
            vertices: 2,
            ..LIMITS
        }));
        assert!(tight(Limits {
            indices: 2,
            ..LIMITS
        }));
    }
}

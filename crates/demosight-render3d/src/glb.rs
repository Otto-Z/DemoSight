use crate::{AgentSkinData, SkinnedPartCpu, SkinnedVertex, Vertex};

/// A real CS2 agent model exported by heatel as GLB, split by material for real texture binding.
#[derive(Clone)]
pub struct AgentPart {
    pub material: String,
    pub normal: Option<String>,
    pub orm: Option<String>,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}
#[derive(Clone)]
pub struct AgentModel {
    pub name: String,
    pub parts: Vec<AgentPart>,
    pub textures: std::collections::HashMap<String, (u32, u32, Vec<u8>)>,
}

/// Parse the JSON and BIN chunks of a GLB exported from a CS2 agent model. Every primitive becomes
/// one AgentPart with its material name (used to find the decoded albedo texture). Vertices are
/// converted from glTF Y-up metres to Hammer Z-up inches.
pub fn parse_agent_glb(glb: &[u8], name: &str) -> Option<AgentModel> {
    if glb.len() < 20 || &glb[0..4] != b"glTF" {
        return None;
    }
    let json_len = u32::from_le_bytes(glb[12..16].try_into().ok()?) as usize;
    let json_end = 20usize.checked_add(json_len)?;
    if json_end > glb.len() {
        return None;
    }
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..json_end]).ok()?;
    let mut bin = &[][..];
    let mut at = json_end;
    while at + 8 <= glb.len() {
        let len = u32::from_le_bytes(glb[at..at + 4].try_into().ok()?) as usize;
        let kind = &glb[at + 4..at + 8];
        let start = at + 8;
        let end = start.checked_add(len)?;
        if end > glb.len() {
            break;
        }
        if kind == b"BIN\0" {
            bin = &glb[start..end];
            break;
        }
        at = end;
    }
    if bin.is_empty() {
        return None;
    }
    let accessors = doc.get("accessors")?.as_array()?;
    let views = doc.get("bufferViews")?.as_array()?;
    let meshes = doc.get("meshes")?.as_array()?;
    let materials = doc.get("materials").and_then(|v| v.as_array());
    let images = doc.get("images").and_then(|v| v.as_array());
    let textures = doc.get("textures").and_then(|v| v.as_array());

    let mut parts: Vec<AgentPart> = Vec::new();
    for mesh in meshes {
        let Some(prims) = mesh.get("primitives").and_then(|v| v.as_array()) else {
            continue;
        };
        for prim in prims {
            let Some(attrs) = prim.get("attributes") else {
                continue;
            };
            let Some(pos_idx) = attrs
                .get("POSITION")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
            else {
                continue;
            };
            let positions = glb_vec3(accessors, views, bin, pos_idx)?;
            if positions.is_empty() {
                continue;
            }
            let normals = attrs
                .get("NORMAL")
                .and_then(|v| v.as_u64())
                .and_then(|v| glb_vec3(accessors, views, bin, v as usize))
                .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; positions.len()]);
            let uvs = attrs
                .get("TEXCOORD_0")
                .and_then(|v| v.as_u64())
                .and_then(|v| glb_vec2(accessors, views, bin, v as usize))
                .unwrap_or_default();
            let indices = prim
                .get("indices")
                .and_then(|v| v.as_u64())
                .and_then(|v| glb_indices(accessors, views, bin, v as usize))
                .unwrap_or_else(|| (0..positions.len() as u32).collect());
            if indices.len() < 3 {
                continue;
            }
            let mat_idx = prim
                .get("material")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let mat_name = mat_idx
                .and_then(|i| materials.and_then(|m| m.get(i)))
                .and_then(|m| m.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            let uri_for = |tex_idx: Option<u64>| -> String {
                tex_idx
                    .and_then(|ti| textures.and_then(|t| t.get(ti as usize)))
                    .and_then(|t| t.get("source"))
                    .and_then(|v| v.as_u64())
                    .and_then(|ii| images.and_then(|im| im.get(ii as usize)))
                    .and_then(|im| im.get("uri"))
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let mat = mat_idx.and_then(|i| materials.and_then(|m| m.get(i)));
            let uri = uri_for(
                mat.and_then(|m| m.get("pbrMetallicRoughness"))
                    .and_then(|p| p.get("baseColorTexture"))
                    .and_then(|b| b.get("index"))
                    .and_then(|v| v.as_u64()),
            );
            let normal_uri = uri_for(
                mat.and_then(|m| m.get("normalTexture"))
                    .and_then(|b| b.get("index"))
                    .and_then(|v| v.as_u64()),
            );
            let orm_uri = uri_for(
                mat.and_then(|m| m.get("pbrMetallicRoughness"))
                    .and_then(|p| p.get("metallicRoughnessTexture"))
                    .and_then(|b| b.get("index"))
                    .and_then(|v| v.as_u64()),
            );
            let normal_opt = if normal_uri.is_empty() {
                None
            } else {
                Some(normal_uri)
            };
            let orm_opt = if orm_uri.is_empty() {
                None
            } else {
                Some(orm_uri)
            };
            let color = base_color(mat);
            let mut vertices = Vec::with_capacity(positions.len());
            for (i, p) in positions.iter().copied().enumerate() {
                let n = normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
                let uv = uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                vertices.push(Vertex {
                    position: demosight_domain::gltf_to_world(p).to_render(),
                    normal: demosight_domain::gltf_dir_to_world(n),
                    uv,
                    color,
                });
            }
            let material_key = if uri.is_empty() { mat_name } else { uri };
            if let Some(existing) = parts.iter_mut().find(|p| p.material == material_key) {
                let base = existing.vertices.len() as u32;
                existing.vertices.extend(vertices);
                existing
                    .indices
                    .extend(indices.into_iter().map(|i| base + i));
                if existing.normal.is_none() {
                    existing.normal = normal_opt.clone();
                }
                if existing.orm.is_none() {
                    existing.orm = orm_opt.clone();
                }
            } else {
                parts.push(AgentPart {
                    material: material_key,
                    normal: normal_opt.clone(),
                    orm: orm_opt.clone(),
                    vertices,
                    indices,
                });
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    let mut embedded = std::collections::HashMap::new();
    if let Some(texs) = doc
        .get("extras")
        .and_then(|e| e.get("ottoTextures"))
        .and_then(|v| v.as_object())
    {
        for (k, meta) in texs {
            let w = meta.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let h = meta.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let off = meta.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let len = meta.get("length").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if w > 0
                && h > 0
                && off.saturating_add(len) <= bin.len()
                && len == (w as usize) * (h as usize) * 4
            {
                embedded.insert(k.clone(), (w, h, bin[off..off + len].to_vec()));
            }
        }
    }
    Some(AgentModel {
        name: name.to_string(),
        parts,
        textures: embedded,
    })
}

/// The colour a material gives to its texture. Models are drawn opaque, so it has no alpha.
fn base_color(material: Option<&serde_json::Value>) -> [f32; 4] {
    let factor = material
        .and_then(|m| m.get("pbrMetallicRoughness"))
        .and_then(|p| p.get("baseColorFactor"))
        .and_then(|v| v.as_array());
    let channel = |i: usize| {
        factor
            .and_then(|f| f.get(i))
            .and_then(|v| v.as_f64())
            .map_or(1.0, |v| v as f32)
    };
    [channel(0), channel(1), channel(2), 1.0]
}

fn glb_accessor<'a>(
    accessors: &'a [serde_json::Value],
    views: &'a [serde_json::Value],
    bin: &'a [u8],
    idx: usize,
) -> Option<(&'a [u8], usize, usize, usize)> {
    let acc = accessors.get(idx)?;
    let view = views.get(acc.get("bufferView")?.as_u64()? as usize)?;
    let start = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let count = acc.get("count")?.as_u64()? as usize;
    let stride = view.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    if start > bin.len() {
        return None;
    }
    Some((
        &bin[start..],
        count,
        stride,
        acc.get("componentType")
            .and_then(|v| v.as_u64())
            .unwrap_or(5126) as usize,
    ))
}
fn glb_vec3(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Option<Vec<[f32; 3]>> {
    let (data, count, stride, _) = glb_accessor(accessors, views, bin, idx)?;
    let step = if stride > 0 { stride } else { 12 };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + 12 > data.len() {
            break;
        }
        out.push([
            f32::from_le_bytes(data[o..o + 4].try_into().ok()?),
            f32::from_le_bytes(data[o + 4..o + 8].try_into().ok()?),
            f32::from_le_bytes(data[o + 8..o + 12].try_into().ok()?),
        ]);
    }
    Some(out)
}
fn glb_vec2(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Option<Vec<[f32; 2]>> {
    let (data, count, stride, _) = glb_accessor(accessors, views, bin, idx)?;
    let step = if stride > 0 { stride } else { 8 };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + 8 > data.len() {
            break;
        }
        out.push([
            f32::from_le_bytes(data[o..o + 4].try_into().ok()?),
            f32::from_le_bytes(data[o + 4..o + 8].try_into().ok()?),
        ]);
    }
    Some(out)
}
fn glb_indices(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Option<Vec<u32>> {
    let (data, count, stride, comp) = glb_accessor(accessors, views, bin, idx)?;
    let elem = match comp {
        5121 => 1,
        5123 => 2,
        _ => 4,
    };
    let step = if stride > 0 { stride } else { elem };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + elem > data.len() {
            break;
        }
        out.push(match elem {
            1 => data[o] as u32,
            2 => u16::from_le_bytes([data[o], data[o + 1]]) as u32,
            _ => u32::from_le_bytes(data[o..o + 4].try_into().ok()?),
        });
    }
    Some(out)
}

/// Parse the skinned (JOINTS_0/WEIGHTS_0) primitives of a heatel-exported agent GLB.
/// Vertices stay in glTF metres/Y-up; joint indices refer to the skin's 94-bone palette.
pub fn parse_agent_skin_glb(glb: &[u8]) -> Option<AgentSkinData> {
    if glb.len() < 20 || &glb[0..4] != b"glTF" {
        return None;
    }
    let json_len = u32::from_le_bytes(glb[12..16].try_into().ok()?) as usize;
    let json_end = 20usize.checked_add(json_len)?;
    if json_end > glb.len() {
        return None;
    }
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..json_end]).ok()?;
    let mut bin = &[][..];
    let mut at = json_end;
    while at + 8 <= glb.len() {
        let len = u32::from_le_bytes(glb[at..at + 4].try_into().ok()?) as usize;
        let kind = &glb[at + 4..at + 8];
        let start = at + 8;
        let end = start.checked_add(len)?;
        if end > glb.len() {
            break;
        }
        if kind == b"BIN\0" {
            bin = &glb[start..end];
            break;
        }
        at = end;
    }
    if bin.is_empty() {
        return None;
    }
    let accessors = doc.get("accessors")?.as_array()?;
    let views = doc.get("bufferViews")?.as_array()?;
    let meshes = doc.get("meshes")?.as_array()?;
    let materials = doc.get("materials").and_then(|v| v.as_array());
    let images = doc.get("images").and_then(|v| v.as_array());
    let textures = doc.get("textures").and_then(|v| v.as_array());
    let mut parts: Vec<SkinnedPartCpu> = Vec::new();
    for mesh in meshes {
        let Some(prims) = mesh.get("primitives").and_then(|v| v.as_array()) else {
            continue;
        };
        for prim in prims {
            let Some(attrs) = prim.get("attributes") else {
                continue;
            };
            let Some(pos_idx) = attrs.get("POSITION").and_then(|v| v.as_u64()) else {
                continue;
            };
            let Some(j_idx) = attrs.get("JOINTS_0").and_then(|v| v.as_u64()) else {
                continue;
            };
            let Some(w_idx) = attrs.get("WEIGHTS_0").and_then(|v| v.as_u64()) else {
                continue;
            };
            let Some(pos) = glb_vec3(accessors, views, bin, pos_idx as usize) else {
                continue;
            };
            let nrm = attrs
                .get("NORMAL")
                .and_then(|v| v.as_u64())
                .and_then(|v| glb_vec3(accessors, views, bin, v as usize))
                .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; pos.len()]);
            let uvs = attrs
                .get("TEXCOORD_0")
                .and_then(|v| v.as_u64())
                .and_then(|v| glb_vec2(accessors, views, bin, v as usize))
                .unwrap_or_default();
            let joints = glb_u16x4(accessors, views, bin, j_idx as usize)?;
            let weights = glb_vec4(accessors, views, bin, w_idx as usize)?;
            let indices = prim
                .get("indices")
                .and_then(|v| v.as_u64())
                .and_then(|v| glb_indices(accessors, views, bin, v as usize))
                .unwrap_or_else(|| (0..pos.len() as u32).collect());
            if indices.len() < 3 || pos.is_empty() {
                continue;
            }
            let mat_idx = prim
                .get("material")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let uri_for = |ti: Option<u64>| -> String {
                ti.and_then(|i| textures.and_then(|t| t.get(i as usize)))
                    .and_then(|t| t.get("source"))
                    .and_then(|v| v.as_u64())
                    .and_then(|ii| images.and_then(|im| im.get(ii as usize)))
                    .and_then(|im| im.get("uri"))
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let mat = mat_idx.and_then(|i| materials.and_then(|m| m.get(i)));
            let base_uri = uri_for(
                mat.and_then(|m| m.get("pbrMetallicRoughness"))
                    .and_then(|p| p.get("baseColorTexture"))
                    .and_then(|b| b.get("index"))
                    .and_then(|v| v.as_u64()),
            );
            let normal_uri = uri_for(
                mat.and_then(|m| m.get("normalTexture"))
                    .and_then(|b| b.get("index"))
                    .and_then(|v| v.as_u64()),
            );
            let orm_uri = uri_for(
                mat.and_then(|m| m.get("pbrMetallicRoughness"))
                    .and_then(|p| p.get("metallicRoughnessTexture"))
                    .and_then(|b| b.get("index"))
                    .and_then(|v| v.as_u64()),
            );
            let color = base_color(mat);
            let mut vertices = Vec::with_capacity(pos.len());
            for (i, p) in pos.iter().copied().enumerate() {
                let n = nrm.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
                let uv = uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                let j = joints.get(i).copied().unwrap_or([0, 0, 0, 0]);
                let w = weights.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 0.0]);
                vertices.push(SkinnedVertex {
                    position: p,
                    normal: n,
                    uv,
                    color,
                    joints: [j[0] as u32, j[1] as u32, j[2] as u32, j[3] as u32],
                    weights: w,
                });
            }
            let material_key = if base_uri.is_empty() {
                format!("mat{}", mat_idx.unwrap_or(0))
            } else {
                base_uri
            };
            if let Some(existing) = parts.iter_mut().find(|p| p.material == material_key) {
                let base = existing.vertices.len() as u32;
                existing.vertices.extend(vertices);
                existing
                    .indices
                    .extend(indices.into_iter().map(|i| base + i));
            } else {
                parts.push(SkinnedPartCpu {
                    material: material_key,
                    normal: (!normal_uri.is_empty()).then_some(normal_uri),
                    orm: (!orm_uri.is_empty()).then_some(orm_uri),
                    vertices,
                    indices,
                });
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(AgentSkinData { parts })
}

fn glb_u16x4(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Option<Vec<[u16; 4]>> {
    let (data, count, stride, _comp) = glb_accessor(accessors, views, bin, idx)?;
    let step = if stride > 0 { stride } else { 8 };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + 8 > data.len() {
            break;
        }
        out.push([
            u16::from_le_bytes([data[o], data[o + 1]]),
            u16::from_le_bytes([data[o + 2], data[o + 3]]),
            u16::from_le_bytes([data[o + 4], data[o + 5]]),
            u16::from_le_bytes([data[o + 6], data[o + 7]]),
        ]);
    }
    Some(out)
}
fn glb_vec4(
    accessors: &[serde_json::Value],
    views: &[serde_json::Value],
    bin: &[u8],
    idx: usize,
) -> Option<Vec<[f32; 4]>> {
    let (data, count, stride, _) = glb_accessor(accessors, views, bin, idx)?;
    let step = if stride > 0 { stride } else { 16 };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        if o + 16 > data.len() {
            break;
        }
        out.push([
            f32::from_le_bytes(data[o..o + 4].try_into().ok()?),
            f32::from_le_bytes(data[o + 4..o + 8].try_into().ok()?),
            f32::from_le_bytes(data[o + 8..o + 12].try_into().ok()?),
            f32::from_le_bytes(data[o + 12..o + 16].try_into().ok()?),
        ]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_drawn_in_the_colour_of_its_material() {
        let json = r#"{"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":36}],
            "materials":[{"name":"sleeve","pbrMetallicRoughness":{"baseColorFactor":[0.13,0.23,0.48,1.0]}}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}]}"#;
        let mut json = json.as_bytes().to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let bin: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut glb = b"glTF".to_vec();
        glb.extend(2u32.to_le_bytes());
        glb.extend((28 + json.len() as u32 + bin.len() as u32).to_le_bytes());
        for (kind, chunk) in [(b"JSON", &json), (b"BIN\0", &bin)] {
            glb.extend((chunk.len() as u32).to_le_bytes());
            glb.extend(kind);
            glb.extend(chunk);
        }
        let model = parse_agent_glb(&glb, "arms").unwrap();
        assert_eq!(model.parts[0].vertices[0].color, [0.13, 0.23, 0.48, 1.0]);
    }
}

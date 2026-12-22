//! On-demand visual reference only. No physical sizes or measured attitude.
use bevy_math::{Mat4, Quat, Vec2, Vec3};
use draco_core::{DecodeLimits, DecoderBuffer, Mesh, MeshDecoder};
use serde_json::Value;
use std::io::Cursor;
use wasm_bindgen::prelude::*;
mod draw;
#[derive(Clone, Copy)]
struct Vertex {
    p: Vec3,
    n: Vec3,
    uv: Vec2,
}
struct Texture {
    w: usize,
    h: usize,
    stride: usize,
    pixels: Vec<u8>,
}
struct Part {
    vertices: Vec<Vertex>,
    faces: Vec<[usize; 3]>,
    color: Vec3,
    texture: Option<Texture>,
}
#[wasm_bindgen]
pub struct Model {
    parts: Vec<Part>,
    rotation: Quat,
    zoom: f32,
}
fn count(v: &Value) -> Option<usize> {
    usize::try_from(v.as_u64()?).ok()
}
fn word(bytes: &[u8], start: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(start..)?.get(..4)?.try_into().ok()?) as usize)
}
struct Glb<'a> {
    doc: Value,
    bin: &'a [u8],
}
impl<'a> Glb<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        if data.len() > 4 * 1024 * 1024
            || data.get(..8)? != b"glTF\x02\0\0\0"
            || word(data, 8)? != data.len()
            || data.get(16..20)? != b"JSON"
        {
            return None;
        }
        let n = word(data, 12)?;
        if n > 512 * 1024 || !n.is_multiple_of(4) {
            return None;
        }
        let doc: Value = serde_json::from_slice(data.get(20..20 + n)?).ok()?;
        let bin = data.get(28 + n..)?;
        if data.get(24 + n..28 + n)? != b"BIN\0"
            || word(data, 20 + n)? != bin.len()
            || doc["asset"]["version"] != "2.0"
            || doc["buffers"].as_array()?.len() != 1
            || doc["buffers"][0].get("uri").is_some()
            || doc["images"]
                .as_array()
                .is_some_and(|items| items.iter().any(|i| i.get("uri").is_some()))
            || doc["extensionsRequired"]
                .as_array()
                .is_some_and(|list| list.iter().any(|x| x != "KHR_draco_mesh_compression"))
        {
            return None;
        }
        let len = count(&doc["buffers"][0]["byteLength"])?;
        if bin.len().checked_sub(len)? > 3 {
            return None;
        }
        Some(Self {
            doc,
            bin: &bin[..len],
        })
    }
    fn view(&self, id: &Value) -> Option<&[u8]> {
        let v = self.doc["bufferViews"].get(count(id)?)?;
        if v["buffer"] != 0 {
            return None;
        }
        let start = match v.get("byteOffset") {
            Some(n) => count(n)?,
            None => 0,
        };
        self.bin.get(start..)?.get(..count(&v["byteLength"])?)
    }
    fn texture(&self, index: &Value, remaining: &mut usize) -> Option<Texture> {
        let tex = self.doc["textures"].get(count(index)?)?;
        let image = self.doc["images"].get(count(&tex["source"])?)?;
        if image["mimeType"] != "image/png" {
            return None;
        }
        let mut decoder = png::Decoder::new(Cursor::new(self.view(&image["bufferView"])?));
        decoder.set_limits(png::Limits {
            bytes: 24 * 1024 * 1024,
        });
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().ok()?;
        let size = reader.output_buffer_size()?;
        *remaining = remaining.checked_sub(size)?;
        let mut pixels = vec![0; size];
        let info = reader.next_frame(&mut pixels).ok()?;
        let stride = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            _ => return None,
        };
        Some(Texture {
            w: info.width as usize,
            h: info.height as usize,
            stride,
            pixels,
        })
    }
    fn part(
        &self,
        p: &Value,
        transform: Mat4,
        remaining: &mut usize,
        points: &mut usize,
        faces: &mut usize,
    ) -> Option<Part> {
        if p.get("mode").is_some_and(|m| m != 4) || p.get("targets").is_some() {
            return None;
        }
        let ext = &p["extensions"]["KHR_draco_mesh_compression"];
        let bytes = self.view(&ext["bufferView"])?;
        let mut mesh = Mesh::new();
        let mut limits = DecodeLimits::default();
        limits.max_points = *points as u64;
        limits.max_faces = *faces as u64;
        limits.max_decoded_bytes = 16 * 1024 * 1024;
        MeshDecoder::new()
            .decode(
                &mut DecoderBuffer::new(bytes).with_limits(limits),
                &mut mesh,
            )
            .ok()?;
        let n = mesh.num_points();
        *points = points.checked_sub(n)?;
        *faces = faces.checked_sub(mesh.num_faces())?;
        let declared = |idx: &Value| count(&self.doc["accessors"].get(count(idx)?)?["count"]);
        if n == 0 || mesh.num_faces() == 0 || declared(&p["indices"])? != mesh.num_faces() * 3 {
            return None;
        }
        let attr = |k: &str, dim| {
            if declared(&p["attributes"][k])? != n {
                return None;
            }
            let a =
                mesh.attribute_by_unique_id(u32::try_from(count(&ext["attributes"][k])?).ok()?)?;
            if a.num_components() != dim {
                return None;
            }
            let values = a.read_values::<f32>(n).ok()?;
            (values.len() == n * usize::from(dim) && values.iter().all(|x| x.is_finite()))
                .then_some(values)
        };
        let pos = attr("POSITION", 3)?;
        let normals = attr("NORMAL", 3)?;
        let m = &self.doc["materials"].get(count(&p["material"])?)?["pbrMetallicRoughness"];
        let color = match m.get("baseColorFactor") {
            Some(v) => {
                let [r, g, b, _]: [f32; 4] = serde_json::from_value(v.clone()).ok()?;
                Vec3::new(r, g, b)
            }
            None => Vec3::ONE,
        };
        let (texture, uv) = match m.get("baseColorTexture") {
            Some(t) if t.get("texCoord").is_none_or(|v| v == 0) => (
                Some(self.texture(&t["index"], remaining)?),
                attr("TEXCOORD_0", 2)?,
            ),
            Some(_) => return None,
            None => (None, vec![0.; n * 2]),
        };
        let normal = transform.inverse().transpose();
        let mut vertices = Vec::with_capacity(n);
        for i in 0..n {
            let p = transform.transform_point3(Vec3::from_slice(&pos[i * 3..]));
            let n = normal
                .transform_vector3(Vec3::from_slice(&normals[i * 3..]))
                .normalize_or_zero();
            if !p.is_finite() || !n.is_finite() {
                return None;
            }
            vertices.push(Vertex {
                p,
                n,
                uv: Vec2::from_slice(&uv[i * 2..]),
            });
        }
        let faces = mesh
            .faces()
            .iter()
            .map(|f| f.map(|i| i.0 as usize))
            .collect::<Vec<_>>();
        if faces.iter().flatten().any(|i| *i >= n) {
            return None;
        }
        Some(Part {
            vertices,
            faces,
            color,
            texture,
        })
    }
    fn load(&self) -> Option<Vec<Part>> {
        let mut parts = Vec::new();
        let mut pixels = 32 * 1024 * 1024;
        let (mut points, mut faces) = (100_000usize, 100_000usize);
        let nodes = self.doc["nodes"].as_array()?;
        if nodes.len() > 256 {
            return None;
        }
        let mut seen = vec![false; nodes.len()];
        let scene = self.doc.get("scene").map(count).unwrap_or(Some(0))?;
        let mut stack = vec![];
        let mut enqueue =
            |list: &Value, parent: Mat4, stack: &mut Vec<(usize, Mat4)>| -> Option<()> {
                for id in list.as_array()? {
                    let i = count(id)?;
                    if std::mem::replace(seen.get_mut(i)?, true) {
                        return None;
                    }
                    stack.push((i, parent))
                }
                Some(())
            };
        enqueue(
            &self.doc["scenes"].get(scene)?["nodes"],
            Mat4::IDENTITY,
            &mut stack,
        )?;
        while let Some((id, parent)) = stack.pop() {
            let node = &nodes[id];
            if node.get("skin").is_some() {
                return None;
            }
            let vec3 = |name: &str, default| match node.get(name) {
                Some(v) => Some(Vec3::from_array(serde_json::from_value(v.clone()).ok()?)),
                None => Some(default),
            };
            let local = if let Some(m) = node.get("matrix") {
                Mat4::from_cols_array(&serde_json::from_value(m.clone()).ok()?)
            } else {
                let rotation = match node.get("rotation") {
                    Some(v) => {
                        Quat::from_array(serde_json::from_value(v.clone()).ok()?).normalize()
                    }
                    None => Quat::IDENTITY,
                };
                Mat4::from_scale_rotation_translation(
                    vec3("scale", Vec3::ONE)?,
                    rotation,
                    vec3("translation", Vec3::ZERO)?,
                )
            };
            let transform = parent * local;
            if !transform.is_finite() || transform.determinant() == 0. {
                return None;
            }
            if let Some(children) = node.get("children") {
                enqueue(children, transform, &mut stack)?
            }
            if let Some(index) = node.get("mesh") {
                for p in self.doc["meshes"].get(count(index)?)?["primitives"].as_array()? {
                    if parts.len() >= 32 {
                        return None;
                    }
                    parts.push(self.part(p, transform, &mut pixels, &mut points, &mut faces)?);
                }
            }
        }
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        for p in parts.iter().flat_map(|p| &p.vertices) {
            lo = lo.min(p.p);
            hi = hi.max(p.p)
        }
        let center = lo.midpoint(hi);
        let radius = parts
            .iter()
            .flat_map(|p| &p.vertices)
            .map(|v| v.p.distance(center))
            .fold(0., f32::max);
        if !radius.is_finite() || radius <= 0. {
            return None;
        }
        for v in parts.iter_mut().flat_map(|p| &mut p.vertices) {
            v.p = (v.p - center) / radius;
        }
        Some(parts)
    }
}
#[wasm_bindgen]
impl Model {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<Model, String> {
        let parts = Glb::parse(bytes)
            .and_then(|g| g.load())
            .ok_or("unsupported GLB")?;
        Ok(Model {
            parts,
            rotation: Quat::from_rotation_x(0.48) * Quat::from_rotation_y(-0.55),
            zoom: 1.,
        })
    }
    pub fn reset(&mut self) {
        self.rotation = Quat::from_rotation_x(0.48) * Quat::from_rotation_y(-0.55);
        self.zoom = 1.;
    }
    pub fn orbit(&mut self, dx: f32, dy: f32, factor: f32) {
        self.rotation =
            (Quat::from_rotation_y(dx) * Quat::from_rotation_x(dy) * self.rotation).normalize();
        self.zoom = (self.zoom * factor).clamp(0.5, 2.5);
    }
}
#[cfg(test)]
mod tests;

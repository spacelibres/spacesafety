//! Orthographic model inspection. One depth buffer per requested frame.
use super::*;
impl Texture {
    fn sample(&self, uv: Vec2) -> Vec3 {
        let u = (uv.x.rem_euclid(1.) * self.w as f32) as usize % self.w;
        let v = (uv.y.rem_euclid(1.) * self.h as f32) as usize % self.h;
        let i = (v * self.w + u) * self.stride;
        let rgb = Vec3::new(
            self.pixels[i] as f32,
            self.pixels[i + 1] as f32,
            self.pixels[i + 2] as f32,
        ) / 255.;
        rgb * rgb
    }
}
struct Frame {
    w: usize,
    h: usize,
    pixels: Vec<u8>,
    depth: Vec<f32>,
    budget: usize,
}
impl Frame {
    fn draw(&mut self, [a, b, c]: [Vertex; 3], part: &Part) -> Result<(), String> {
        let d = (b.p - a.p).truncate();
        let e = (c.p - a.p).truncate();
        let det = d.perp_dot(e);
        if det.abs() < 1e-5 {
            return Ok(());
        }
        let lo = a.p.min(b.p).min(c.p).floor();
        let hi = a.p.max(b.p).max(c.p).ceil();
        let x0 = lo.x as usize;
        let y0 = lo.y as usize;
        let x1 = self.w.min(hi.x as usize);
        let y1 = self.h.min(hi.y as usize);
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        self.budget = self
            .budget
            .checked_sub((x1 - x0) * (y1 - y0))
            .ok_or("model too complex")?;
        for y in y0..y1 {
            for x in x0..x1 {
                let r = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a.p.truncate();
                let u = r.perp_dot(e) / det;
                let v = d.perp_dot(r) / det;
                let t = 1. - u - v;
                if u < 0. || v < 0. || t < 0. {
                    continue;
                }
                let z = a.p.z * t + b.p.z * u + c.p.z * v;
                let i = y * self.w + x;
                if z <= self.depth[i] {
                    continue;
                }
                self.depth[i] = z;
                let n = (a.n * t + b.n * u + c.n * v).normalize_or_zero();
                let light = 0.23 + 0.77 * n.dot(Vec3::new(-0.42, 0.64, 0.64)).max(0.);
                let tex = part
                    .texture
                    .as_ref()
                    .map_or(Vec3::ONE, |tex| tex.sample(a.uv * t + b.uv * u + c.uv * v));
                let rgb = (part.color * tex * light)
                    .to_array()
                    .map(|c| (255. * c.sqrt()) as u8);
                self.pixels[4 * i..4 * i + 3].copy_from_slice(&rgb);
                self.pixels[4 * i + 3] = 255;
            }
        }
        Ok(())
    }
}
#[wasm_bindgen]
impl Model {
    pub fn render(&self, w: usize, h: usize) -> Result<Vec<u8>, String> {
        if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
            return Err("invalid viewport".into());
        }
        let mut frame = Frame {
            w,
            h,
            pixels: vec![0; w * h * 4],
            depth: vec![f32::NEG_INFINITY; w * h],
            budget: 32_000_000,
        };
        let scale = w.min(h) as f32 * 0.46 * self.zoom;
        for part in &self.parts {
            let vertices = part
                .vertices
                .iter()
                .map(|v| {
                    let p = self.rotation * v.p;
                    Vertex {
                        p: Vec3::new(
                            w as f32 * 0.5 + p.x * scale,
                            h as f32 * 0.5 - p.y * scale,
                            p.z,
                        ),
                        n: self.rotation * v.n,
                        uv: v.uv,
                    }
                })
                .collect::<Vec<_>>();
            for f in &part.faces {
                frame.draw(f.map(|id| vertices[id]), part)?
            }
        }
        Ok(frame.pixels)
    }
}

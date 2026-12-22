//! Local orthographic raster pass for SpaceEyes Bevy scenes.
use crate::scene;
use bevy::math::Vec3;
use wasm_bindgen::prelude::*;
const LAND: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/land.bin"));
type Color = [u8; 3];
fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0., 1.)) as u8)
}
#[wasm_bindgen]
pub struct Globe {
    points: Vec<Vec3>,
    fleet: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    width: i32,
    height: i32,
    colors: [Color; 3],
    pixels: Vec<u8>,
    screen: Vec<Option<(i32, i32, f32)>>,
}
#[wasm_bindgen]
impl Globe {
    #[wasm_bindgen(constructor)]
    pub fn new(input: &str, frame: &str, palette: &[u8]) -> Result<Globe, String> {
        let points = scene::positions(input, frame).ok_or("invalid SpaceEyes scene")?;
        if palette.len() != 9 {
            return Err("invalid palette".into());
        }
        let colors = std::array::from_fn(|i| palette[i * 3..i * 3 + 3].try_into().unwrap());
        let mut view = Self {
            points,
            fleet: !frame.is_empty(),
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
            width: 0,
            height: 0,
            colors,
            pixels: vec![],
            screen: vec![],
        };
        view.center(0);
        Ok(view)
    }
    pub fn center(&mut self, i: usize) {
        if let Some(v) = self.points.get(i) {
            self.yaw = v.y.atan2(v.x);
            self.pitch = v.z.atan2(v.x.hypot(v.y));
            self.zoom = (1.12 / v.length()).clamp(0.03, 1.);
        }
    }
    pub fn orbit(&mut self, dx: f32, dy: f32, scale: f32) {
        self.yaw -= dx;
        self.pitch = (self.pitch + dy).clamp(-1.57, 1.57);
        self.zoom = (self.zoom * scale).clamp(0.02, 6.);
    }
    pub fn pick(&self, x: i32, y: i32) -> i32 {
        self.screen
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let (u, v, z) = (*p)?;
                let d = (u as f32 - x as f32).powi(2) + (v as f32 - y as f32).powi(2);
                (d <= 64.).then_some((i, d, z))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
            .map_or(-1, |p| p.0 as i32)
    }
    pub fn render(&mut self, w: i32, h: i32, selected: usize) -> Result<Vec<u8>, String> {
        if !(1..=1600).contains(&w) || !(1..=1600).contains(&h) || selected >= self.points.len() {
            return Err("invalid viewport".into());
        }
        self.width = w;
        self.height = h;
        let [bg, accent, ink] = self.colors;
        let r = w.min(h) as f32 * 0.385 * self.zoom;
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let front = Vec3::new(cy * cp, sy * cp, sp);
        let right = Vec3::new(-sy, cy, 0.);
        let up = front.cross(right);
        self.pixels.resize((w * h * 4) as usize, 255);
        for (k, pixel) in self.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (k as i32 % w - w / 2) as f32 / r;
            let y = (h / 2 - k as i32 / w) as f32 / r;
            let q = 1. - x * x - y * y;
            let color = if q > 0. {
                let z = q.sqrt();
                let v = right * x + up * y + front * z;
                let u = 0.5 + v.y.atan2(v.x) / std::f32::consts::TAU;
                let t = 0.5 - v.z.clamp(-1., 1.).asin() / std::f32::consts::PI;
                let a = (u * 2048.) as usize % 2048;
                let b = ((t * 1024.) as usize).min(1023);
                let land = LAND[b * 256 + a / 8] & (1 << (a % 8)) != 0;
                let light = (0.66 * z - 0.5 * x + 0.55 * y).max(0.);
                let grid = (u * 12.).fract() < 0.006 || (t * 6.).fract() < 0.006;
                let surface = mix(
                    bg,
                    accent,
                    if land {
                        0.32 + 0.35 * light
                    } else {
                        0.07 + 0.14 * light
                    },
                );
                let surface = mix(surface, ink, if grid { 0.14 } else { 0. });
                mix(surface, accent, 0.85 * (1. - z).powi(5))
            } else {
                mix(bg, accent, 0.44 * (1. + q * 3.).max(0.).powi(4))
            };
            pixel[..3].copy_from_slice(&color);
        }
        self.screen.clear();
        for &p in &self.points {
            let x = p.dot(right);
            let y = p.dot(up);
            let z = p.dot(front);
            self.screen.push((z >= 0. || x * x + y * y >= 1.).then(|| {
                (
                    w / 2 + (x * r).round() as i32,
                    h / 2 - (y * r).round() as i32,
                    z,
                )
            }));
        }
        for i in 0..self.screen.len() {
            if let Some((x, y, z)) = self.screen[i] {
                if self.fleet {
                    let radius = i32::from(self.points.len() < 6000 || self.zoom > 1.6);
                    self.dot(
                        x,
                        y,
                        radius,
                        if z < 0. {
                            mix(bg, accent, 0.6)
                        } else {
                            mix(accent, ink, 0.45)
                        },
                    );
                } else if i > 0
                    && let Some((a, b, _)) = self.screen[i - 1]
                {
                    let n = (a - x).abs().max((b - y).abs()).clamp(1, 4096);
                    for j in 0..=n {
                        self.dot(
                            a + ((x - a) as f32 * j as f32 / n as f32) as i32,
                            b + ((y - b) as f32 * j as f32 / n as f32) as i32,
                            1,
                            accent,
                        )
                    }
                }
            }
        }
        if let Some((x, y, _)) = self.screen[selected] {
            self.dot(x, y, 10, ink);
            self.dot(x, y, 8, bg);
            self.dot(x, y, 5, accent);
        }
        Ok(std::mem::take(&mut self.pixels))
    }
}
impl Globe {
    fn dot(&mut self, x: i32, y: i32, r: i32, color: Color) {
        for j in -r..=r {
            for i in -r..=r {
                if i * i + j * j <= r * r
                    && (0..self.width).contains(&(x + i))
                    && (0..self.height).contains(&(y + j))
                {
                    let n = (((y + j) * self.width + x + i) * 4) as usize;
                    self.pixels[n..n + 3].copy_from_slice(&color);
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn near_side_picking_and_camera() {
        let mut g = Globe::new(
            "[[1,7000000,0,0,0],[2,-7000000,0,0,0]]",
            r#"{"ms":1700000000000,"axes":[[1,0,0],[0,1,0],[0,0,1]]}"#,
            &[0, 0, 0, 10, 100, 100, 255, 255, 255],
        )
        .unwrap();
        assert_eq!(g.render(320, 200, 0).unwrap().len(), 320 * 200 * 4);
        assert_eq!(g.pick(160, 100), 0);
        assert_eq!(g.pick(0, 0), -1);
        g.orbit(std::f32::consts::PI, 0., 2.);
        g.render(320, 200, 1).unwrap();
        assert_eq!(g.pick(160, 100), 1);
        assert!(g.render(320, 200, 2).is_err());
    }
}

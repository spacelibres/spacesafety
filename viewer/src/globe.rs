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
    motion: Option<scene::Motion>,
    fleet: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    width: i32,
    height: i32,
    colors: [Color; 3],
    pixels: Vec<u8>,
    screen: Vec<Option<(i32, i32, f32)>>,
    review: Vec<usize>,
    visible: Vec<bool>,
    warning: Color,
}
#[wasm_bindgen]
impl Globe {
    #[wasm_bindgen(constructor)]
    pub fn new(input: &str, frame: &str, palette: &[u8]) -> Result<Globe, String> {
        let (points, motion) = scene::load(input, frame).ok_or("invalid SpaceEyes scene")?;
        if palette.len() != 9 {
            return Err("invalid palette".into());
        }
        let colors = std::array::from_fn(|i| palette[i * 3..i * 3 + 3].try_into().unwrap());
        let mut view = Self {
            points,
            motion,
            fleet: !frame.is_empty(),
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
            width: 0,
            height: 0,
            colors,
            pixels: vec![],
            screen: vec![],
            review: vec![],
            visible: vec![],
            warning: colors[2],
        };
        view.center(0);
        Ok(view)
    }
    /// Keep the camera across validated fleet snapshots. Point indices, masks,
    /// pixels and motion belong to the new epoch and must never be inherited.
    pub fn inherit_view(&mut self, previous: &Globe) -> Result<(), String> {
        if !self.fleet || !previous.fleet {
            return Err("expected fleet".into());
        }
        self.yaw = previous.yaw;
        self.pitch = previous.pitch;
        self.zoom = previous.zoom;
        self.screen.clear();
        Ok(())
    }
    pub fn advance(&mut self, seconds: u32) -> bool {
        self.motion
            .as_mut()
            .is_some_and(|m| m.advance(seconds, &mut self.points))
    }
    pub fn altitude(&self, i: usize) -> i32 {
        self.points
            .get(i)
            .map_or(0, |p| (p.length() * 6378.137 - 6371.).round() as i32)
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
    /// Restrict drawing and picking without renumbering the live orbital scene.
    /// An empty list restores all targets. Validate before replacing the mask.
    pub fn filter_fleet(&mut self, indices: &[u32]) -> Result<(), String> {
        if !self.fleet
            || indices.len() > self.points.len()
            || indices.iter().any(|&i| i as usize >= self.points.len())
        {
            return Err("invalid fleet filter".into());
        }
        self.screen.clear();
        self.visible.clear();
        if !indices.is_empty() {
            self.visible.resize(self.points.len(), false);
            for &i in indices {
                self.visible[i as usize] = true;
            }
        }
        Ok(())
    }
    /// Mark one source at a time, bounded by the 2048-pair local sweep.
    pub fn mark_review(&mut self, indices: &[u32], warning: &[u8]) -> Result<(), String> {
        if !self.fleet
            || indices.len() > 4096
            || warning.len() != 3
            || indices.iter().any(|&i| i as usize >= self.points.len())
        {
            return Err("invalid review selection".into());
        }
        self.review = indices.iter().map(|&i| i as usize).collect();
        self.review.sort_unstable();
        self.review.dedup();
        self.warning.copy_from_slice(warning);
        Ok(())
    }
    pub fn pick(&self, x: i32, y: i32) -> i32 {
        // Ordinary points are dense enough to fill a marker's hit area.
        if let Some((i, _, _)) = self
            .review
            .iter()
            .filter_map(|&i| {
                let (u, v, z) = self.screen.get(i).copied().flatten()?;
                let d = (u as f32 - x as f32).powi(2) + (v as f32 - y as f32).powi(2);
                (d <= 49.).then_some((i, d, z))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
        {
            return i as i32;
        }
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
        for (i, &p) in self.points.iter().enumerate() {
            if !self.visible.is_empty() && !self.visible[i] {
                self.screen.push(None);
                continue;
            }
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
        for j in 0..self.review.len() {
            if let Some((x, y, _)) = self.screen[self.review[j]] {
                self.dot(x, y, 7, bg);
                self.dot(x, y, 6, self.warning);
                self.dot(x, y, 4, bg);
                self.dot(x, y, 2, self.warning);
            }
        }
        if let Some((x, y, _)) = self.screen[selected] {
            self.dot(x, y, 10, ink);
            self.dot(x, y, 8, bg);
            self.dot(
                x,
                y,
                5,
                if self.review.binary_search(&selected).is_ok() {
                    self.warning
                } else {
                    accent
                },
            );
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
    fn bounded_motion_and_rotation() {
        let frame = r#"{"ms":1700000000000,"motion":true,"axes":[[1,0,0],[0,1,0],[0,0,1]]}"#;
        let make = || {
            Globe::new(
                "[[1,7000000,0,0,629,0,754605,0],[2,42164169,0,0,35793,0,307466,0]]",
                frame,
                &[0; 9],
            )
            .unwrap()
        };
        let mut g = make();
        assert!(g.advance(1));
        assert!(g.points[0].y > 0.);
        assert!(!g.advance(0));
        assert!(g.advance(300));
        let mut h = make();
        for i in 1..=300 {
            assert!(h.advance(i))
        }
        assert!((g.points[0] - h.points[0]).length() < 1e-6);
        assert!(g.points[1].y.abs() < 0.0001);
        let old = g.points.clone();
        assert!(!g.advance(301));
        assert_eq!(old, g.points);
        g.orbit(0.3, -0.1, 1.25);
        g.filter_fleet(&[1]).unwrap();
        let mut next = make();
        let initial = next.points.clone();
        next.inherit_view(&g).unwrap();
        assert_eq!((next.yaw, next.pitch, next.zoom), (g.yaw, g.pitch, g.zoom));
        assert_eq!(next.points, initial);
        assert!(next.visible.is_empty() && next.advance(1));
        assert!(Globe::new("[[1,7000000,0,0,629]]", frame, &[0; 9]).is_err());
    }
    #[test]
    fn review_priority_and_occlusion() {
        let mut g = Globe::new(
            "[[1,7000000,0,0,0],[2,7000000,350000,0,0],[3,-7000000,0,0,0],[4,7000000,2500000,0,0]]",
            r#"{"ms":1700000000000,"axes":[[1,0,0],[0,1,0],[0,0,1]]}"#,
            &[0, 0, 0, 10, 100, 100, 255, 255, 255],
        )
        .unwrap();
        g.mark_review(&[1, 1, 2], &[225, 175, 75]).unwrap();
        assert_eq!(g.review, [1, 2]);
        assert!(g.mark_review(&[4], &[1, 2, 3]).is_err());
        assert!(g.mark_review(&[1; 4097], &[1, 2, 3]).is_err());
        g.mark_review(&[1; 4096], &[1, 2, 3]).unwrap();
        assert_eq!(g.review, [1]);
        g.mark_review(&[1, 2], &[225, 175, 75]).unwrap();
        let pixels = g.render(320, 200, 3).unwrap();
        assert!(g.screen[2].is_none());
        assert_eq!(g.pick(160, 100), 1);
        let (x, y, _) = g.screen[1].unwrap();
        let offset = ((y * 320 + x) * 4) as usize;
        assert_eq!(&pixels[offset..offset + 3], &[225, 175, 75]);
        g.filter_fleet(&[0, 2]).unwrap();
        assert_eq!(g.pick(160, 100), -1);
        assert!(g.filter_fleet(&[4]).is_err());
        g.render(320, 200, 1).unwrap();
        assert!(g.screen[1].is_none() && g.screen[2].is_none());
        assert_eq!(g.pick(160, 100), 0);
        g.filter_fleet(&[]).unwrap();
        g.render(320, 200, 3).unwrap();
        assert_eq!(g.pick(160, 100), 1);
        g.mark_review(&[], &[1, 2, 3]).unwrap();
        assert_eq!(g.pick(160, 100), 0);
    }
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

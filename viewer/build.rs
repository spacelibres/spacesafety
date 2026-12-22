//! Rasterize Natural Earth 1:110m land polygons once. Even-odd scanline fill.
fn main() {
    println!("cargo:rerun-if-changed=land.geojson");
    let data: serde_json::Value = serde_json::from_str(include_str!("land.geojson")).unwrap();
    let mut mask = vec![0u8; 2048 * 1024 / 8];
    let mut rows = vec![Vec::new(); 1024];
    for f in data["features"].as_array().unwrap() {
        assert_eq!(f["geometry"]["type"], "Polygon");
        for ring in f["geometry"]["coordinates"].as_array().unwrap() {
            for pair in ring.as_array().unwrap().windows(2) {
                let point = |i: usize| {
                    (
                        (pair[i][0].as_f64().unwrap() + 180.) * 2048. / 360.,
                        (90. - pair[i][1].as_f64().unwrap()) * 1024. / 180.,
                    )
                };
                let (a, b) = point(0);
                let (c, d) = point(1);
                let start = (b.min(d) - 0.5).ceil() as usize;
                let end = (b.max(d) - 0.5).ceil() as usize;
                for (n, row) in rows[start..end].iter_mut().enumerate() {
                    row.push(a + ((start + n) as f64 + 0.5 - b) * (c - a) / (d - b))
                }
            }
        }
    }
    for (y, row) in rows.iter_mut().enumerate() {
        row.sort_by(f64::total_cmp);
        assert_eq!(row.len() % 2, 0);
        for edge in row.as_chunks::<2>().0 {
            for x in (edge[0] - 0.5).ceil() as usize..(edge[1] - 0.5).ceil() as usize {
                mask[y * 256 + x / 8] |= 1 << (x % 8);
            }
        }
    }
    std::fs::write(
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("land.bin"),
        mask,
    )
    .unwrap();
}

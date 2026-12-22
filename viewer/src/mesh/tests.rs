use super::*;
#[test]
fn invalid_envelopes() {
    for data in [vec![], vec![0; 28], vec![0; 4 * 1024 * 1024 + 1]] {
        assert!(Model::new(&data).is_err())
    }
    let mut raw = b"glTF\x02\0\0\0\x1c\0\0\0\xfc\xff\xff\xffJSON\0\0\0\0BIN\0".to_vec();
    assert!(Glb::parse(&raw).is_none());
    raw[12] = 0;
    assert!(Glb::parse(&raw).is_none());
}
#[test]
fn sparse_or_cyclic_scene_is_rejected() {
    let glb = Glb {
        bin: &[0; 4],
        doc: serde_json::json!({"nodes":[{"children":[0]}],"scenes":[{"nodes":[0]}],"bufferViews":[{"buffer":0,"byteOffset":3,"byteLength":3}]}),
    };
    assert!(glb.load().is_none());
    assert!(glb.view(&Value::from(0)).is_none());
    assert!(glb.view(&Value::from(1)).is_none());
}
#[test]
#[ignore = "local NASA Hubble A"]
fn hubble() {
    let bytes = std::fs::read(std::env::var("SS_TEST_GLB").unwrap()).unwrap();
    let mut m = Model::new(&bytes).unwrap();
    assert_eq!(m.parts.len(), 5);
    assert!(
        m.parts
            .iter()
            .all(|p| p.texture.is_some() && !p.faces.is_empty())
    );
    assert!(m.render(1025, 200).is_err());
    let first = m.render(400, 320).unwrap();
    assert!(first.iter().skip(3).step_by(4).filter(|v| **v != 0).count() > 3000);
    m.orbit(0.6, 0.4, 1.2);
    assert!(m.render(400, 320).unwrap() != first);
    m.reset();
    assert!(m.render(400, 320).unwrap() == first);
    let mut glb = Glb::parse(&bytes).unwrap();
    glb.doc["nodes"][1]["children"] = serde_json::json!([22]);
    assert!(glb.load().is_none());
    let mut glb = Glb::parse(&bytes).unwrap();
    glb.doc["accessors"][0]["count"] = Value::from(1);
    assert!(glb.load().is_none());
    let mut glb = Glb::parse(&bytes).unwrap();
    glb.doc["images"][1]["uri"] = Value::from("https://example.invalid/map.png");
    let mut json = serde_json::to_vec(&glb.doc).unwrap();
    while !json.len().is_multiple_of(4) {
        json.push(b' ')
    }
    let mut data = bytes[..20].to_vec();
    data[12..16].copy_from_slice(&(json.len() as u32).to_le_bytes());
    data.extend(json);
    data.extend_from_slice(&bytes[20 + word(&bytes, 12).unwrap()..]);
    let len = data.len() as u32;
    data[8..12].copy_from_slice(&len.to_le_bytes());
    assert!(Glb::parse(&data).is_none());
}

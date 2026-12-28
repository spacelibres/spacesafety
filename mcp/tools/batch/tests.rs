use super::*;
fn input(n: usize, points: usize) -> Value {
    let tracks:Vec<_>=(0..n).map(|id|{
        let samples:Vec<_>=(0..points).map(|k|json!({"epoch_ms":k*60000,"position_km":[6900,0,0],"velocity_km_s":[0,7,0]})).collect();
        json!({"id":id.to_string(),"samples":samples})
    }).collect();
    json!({"frame":"EME2000","tracks":tracks})
}
#[test]
fn bounded_request() {
    let v = run(input(16, 256)).unwrap();
    assert_eq!(v["pairs"].as_array().unwrap().len(), 120);
    assert!(run(input(16, 257)).is_err());
    assert!(run(input(17, 2)).is_err());
    assert!(run(input(2, 2049)).is_err());
    let mut request = input(3, 2);
    request["tracks"][2]["radius_m"] = json!(0.);
    assert!(run(request).is_err());
    let mut request = input(16, 8);
    for (i, t) in request["tracks"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        for (k, p) in t["samples"].as_array_mut().unwrap().iter_mut().enumerate() {
            p["epoch_ms"] = json!(k * 600000);
            p["position_km"][1] = json!(if k % 2 == 0 { i as i32 } else { -(i as i32) });
        }
    }
    assert!(
        run(request)
            .unwrap_err()
            .to_string()
            .contains("batch event limit exceeded")
    );
}

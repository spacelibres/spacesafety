use super::*;
const REV: &str = "1234567890123456789012345678901234567890";
fn tree() -> Value {
    json!({"sha":REV,"truncated":false,"tree":[
    {"type":"blob","mode":"100644","size":1,"path":"3D Models/X (B)/other.png"},
    {"type":"blob","mode":"100644","size":2,"path":"3D Models/X (B)/sat.png"},
    {"type":"blob","mode":"100644","size":5000000,"path":"3D Models/X (B)/sat.glb"}]})
}
#[test]
fn inventory() {
    let rows = records(&tree(), REV).unwrap();
    assert_eq!(rows[0].preview.as_ref().unwrap().bytes, 2);
    assert_eq!(title("3D Models/X (B)"), "X");
    assert_eq!(title("3D Models/X (ISS)"), "X (ISS)");
    let mut db = Connection::open_in_memory().unwrap();
    publish(&mut db, REV, &rows).unwrap();
    let id = "nasa:3D Models/X (B)/sat.glb";
    assert!(download(&db, id, false, |_, _| panic!()).is_err());
    db.execute("UPDATE model_asset SET local_path='old'", [])
        .unwrap();
    publish(&mut db, REV, &rows).unwrap();
    assert_eq!(
        db.query_row("SELECT local_path FROM model_asset", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "old"
    );
    db.execute("UPDATE model_asset SET source='spacebook'", [])
        .unwrap();
    assert!(publish(&mut db, REV, &rows).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM nasa_resource", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    for path in [
        "3D Models/../file.glb",
        "3D Models/a\\b.glb",
        "/x.glb",
        "file:///x.glb",
    ] {
        let mut t = tree();
        t["tree"][2]["path"] = json!(path);
        assert!(records(&t, REV).is_err())
    }
    let mut t = tree();
    t["truncated"] = json!(true);
    assert!(records(&t, REV).is_err());
    let mut t = tree();
    t["tree"][0] = t["tree"][2].clone();
    assert!(records(&t, REV).is_err());
    assert!(check(b"<html>", "glb", 6).is_err());
    assert!(check(b"\x89PNG\r\n\x1a\n", "png", 40).is_err());
}

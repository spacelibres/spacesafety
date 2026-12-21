use super::*;

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn public_downloads() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap())
        .canonicalize()
        .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "ss-export-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("test.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch(include_str!("../../src/public.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE credentials(fingerprint,operator_id,revoked_at);
    INSERT INTO operators(id,name,email,created_at,updated_at) VALUES('a','A','private','t','t');
    INSERT INTO objects VALUES('o','a','=机,\"A\"',42,2.5,1,1,'t','t'),('z','a','Test',NULL,1,0,0,'t','t');
    CREATE TABLE master_object(norad_id,cospar_id,object_class,country,mass_kg,cross_section_avg_m2,manufacturer);
    INSERT INTO master_object VALUES(42,'launch','payload','CN',0,2,'Maker');
    CREATE TABLE object_classification(norad_id INTEGER PRIMARY KEY,constellation,regime,purpose_group);
    INSERT INTO object_classification VALUES(1,'Fleet','LEO','science');
    WITH RECURSIVE ids(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM ids WHERE i<1002)
        INSERT INTO ct_satcat(norad,name) SELECT i,'卫星'||i FROM ids;
    CREATE TABLE space_track_cdm_public(cdm_id TEXT,created,tca,min_range_km REAL,pc REAL,sat1_norad,sat1_name,sat1_object_type,sat1_rcs,sat2_norad,sat2_name,sat2_object_type,sat2_rcs);
    INSERT INTO space_track_cdm_public VALUES
    ('old','2020','2099-01-01T00:00:00.000Z',1,1.0,1,'A',NULL,NULL,2,'B',NULL,NULL),
    ('new','2021','2099-01-01T00:01:00.000Z',0.012,NULL,2,'UNKNOWN 2','DEBRIS','SMALL',1,'A','PAYLOAD','LARGE'),
    ('later','2022','2099-01-01T00:02:00.001Z',2,0.0,1,'A',NULL,NULL,2,'B',NULL,NULL),
    ('past','2022','2001-01-01T00:00:00.000Z',3,0.0001,1,'A',NULL,NULL,3,'C',NULL,NULL);").unwrap();
    let s = launch_with(&path, &pki, false, 600, None, None, |cmd| {
        cmd.current_dir(&dir)
            .env_remove("SPACE_SAFETY_RISK_THRESHOLDS");
    });
    let get = |q: &str| request(&s, &pki, false, &format!("/api/export?{q}"), None, 200);
    let json =
        |q: &str| serde_json::from_str::<Value>(&get(&format!("{q}&format=json")).1).unwrap();
    let (h, csv) = get("alive=true&norad=42&name=%E6%9C%BA");
    assert!(h.contains("content-disposition: attachment; filename=\"objects-"));
    assert!(h.contains("filename*=UTF-8''objects-"));
    assert!(csv.starts_with("\u{feff}id,object_name"));
    assert!(
        csv.ends_with("\r\no,\"'=机,\"\"A\"\"\",42,A,payload,CN,launch,0,0.0025,true,true\r\n"),
        "{csv}"
    );
    let objects = json("what=objects&alive=true");
    assert_eq!(objects["count"], 1);
    assert_eq!(objects["result"][0]["hardBodyRadius"], 2.5);
    assert_eq!(objects["result"][0]["objectName"], "=机,\"A\"");
    assert!(!objects.to_string().contains("private"));
    let (h, csv) = get("what=catalogue");
    assert!(h.contains("x-matched-rows: 1002") && h.contains("x-returned-rows: 1000"));
    assert_eq!(csv.lines().count(), 1001);
    let cat = json("what=catalogue&norad=1");
    assert_eq!(cat["result"][0]["regime"], "LEO");
    let events = json("what=conjunctions");
    assert_eq!(events["count"], 3);
    assert_eq!(events["result"][0]["pc"], 0.);
    assert_eq!(events["result"][2]["band"], "high");
    let merged = &events["result"][1];
    assert_eq!(merged["messageCount"], 2);
    assert_eq!(merged["cdmId"], "new");
    assert_eq!(merged["object1Rcs"], "LARGE");
    assert_eq!(merged["object2Uncatalogued"], true);
    assert_eq!(merged["band"], "unknown");
    assert_eq!(merged.get("pc"), Some(&Value::Null));
    assert_eq!(json("what=conjunctions&upcoming=1")["count"], 2);
    let (_, csv) = get("what=conjunctions&upcoming=1");
    assert!(csv.contains(",,0.012,2,1,A,2,UNKNOWN 2,true"));
    for q in ["what=cdms", "format=xml", "norad=-1", "alive=wrong"] {
        request(&s, &pki, false, &format!("/api/export?{q}"), None, 400);
    }
    request(&s, &pki, false, "/api/v1/object", None, 401);
    request(&s, &pki, false, "/api/export", Some("{}"), 401);
    drop((s, db));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

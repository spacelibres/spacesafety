use super::*;

#[test]
fn only_fixed_members_are_allowed() {
    for (path, _) in viewer::FILES {
        assert_eq!(
            selected(format!("package/Build/Cesium/{path}").as_bytes()),
            Some(path)
        )
    }
    for name in [
        "package/Build/Cesium/../Cesium.js",
        "package/Build/Cesium/index.js",
        "package/Build/Cesium/Workers/test.js",
        "/package/LICENSE.md",
        "package/Build/Cesium/Assets/Textures/NaturalEarthII/1/4/0.jpg",
    ] {
        assert_eq!(selected(name.as_bytes()), None)
    }
}

#[test]
fn bad_input_cannot_replace_a_good_directory() -> Result<()> {
    let stage = Stage::new(&std::env::temp_dir().join("viewer"))?;
    let dir = &stage.0;
    let dest = dir.join("live");
    fs::create_dir(&dest)?;
    fs::write(dest.join("keep"), "previous")?;
    let archive = dir.join("bad.tgz");
    fs::File::create_new(&archive)?.set_len(SIZE)?;
    assert!(prepare(&archive, &dest).is_err());
    let new = dir.join("new");
    assert!(
        prepare(&archive, &new)
            .unwrap_err()
            .to_string()
            .contains("SHA-512")
    );
    assert!(!new.exists());
    assert!(switch(&new, &dest, &dir.join("backup")).is_err());
    assert_eq!(fs::read_to_string(dest.join("keep"))?, "previous");
    assert!(validate(&dest).is_err());
    fs::write(dest.join("Cesium.js"), "bad")?;
    assert!(
        viewer::read(
            &dest,
            "Cesium.js",
            viewer::FILES
                .iter()
                .find(|(k, _)| *k == "Cesium.js")
                .unwrap()
                .1
        )
        .is_err()
    );
    fs::write(
        dir.join("package.json"),
        r#"{"name":"cesium","version":"1.0.0"}"#,
    )?;
    assert!(legacy(dir, &dest).is_err());
    assert!(dest.join("keep").exists());
    Ok(())
}

#[test]
#[ignore = "requires local official CesiumJS archive and installed legacy package"]
fn compare_real_distributions() -> Result<()> {
    let stage = Stage::new(&std::env::temp_dir().join("viewer"))?;
    let dir = &stage.0;
    let full = dir.join("legacy");
    let small = dir.join("viewer");
    prepare(Path::new(&std::env::var("SS_TEST_CESIUM")?), &small)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules/cesium");
    legacy(&root, &full)?;
    fs::write(full.join("stale"), "old")?;
    legacy(&root, &full)?;
    assert!(!full.join("stale").exists());
    for name in ["Workers", "Assets", "ThirdParty", "Widgets"] {
        assert!(full.join(name).is_dir())
    }
    assert!(!small.join("Workers").exists());
    assert!(!full.join("index.js").exists());
    for name in NOTICES {
        assert_eq!(fs::read(small.join(name))?, fs::read(root.join(name))?)
    }
    for (name, _) in viewer::FILES {
        assert_eq!(fs::read(small.join(name))?, fs::read(full.join(name))?)
    }
    Ok(())
}

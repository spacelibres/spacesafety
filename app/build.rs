//! Embed dependency provenance without network requests or hard-coded release numbers.
fn main() {
    #[cfg(feature = "http")]
    replay_assets();
    #[cfg(feature = "worker")]
    {
        println!("cargo:rerun-if-changed=../proto/worker.proto");
        let mut config = tonic_prost_build::Config::new();
        #[cfg(windows)]
        config.protoc_executable(protoc_bin_vendored_win32::protoc_bin_path());
        tonic_prost_build::configure()
            .build_server(true)
            .build_transport(false)
            .compile_with_config(config, &["../proto/worker.proto"], &["../proto"])
            .expect("worker protocol");
    }
    println!("cargo:rerun-if-changed=Cargo.lock");
    let lock = std::fs::read_to_string("Cargo.lock").expect("Cargo.lock");
    let package = lock
        .split("[[package]]")
        .find(|p| p.lines().any(|s| s == "name = \"spaceenv\""))
        .expect("spaceenv package");
    let field = |prefix: &str| {
        package
            .lines()
            .find_map(|s| s.strip_prefix(prefix))
            .and_then(|s| s.strip_suffix('"'))
            .expect("SpaceEnv identity")
    };
    let version = field("version = \"");
    let (_, sha) = field("source = \"")
        .rsplit_once('#')
        .expect("SpaceEnv git source");
    assert!(sha.len() == 40 && sha.bytes().all(|c| c.is_ascii_hexdigit()));
    println!("cargo:rustc-env=SPACEENV_VERSION={version}");
    println!("cargo:rustc-env=SPACEENV_COMMIT={sha}");
}

#[cfg(feature = "http")]
fn replay_assets() {
    use std::{env, fs, path::Path, process::Command};
    println!("cargo:rerun-if-env-changed=SPACE_SAFETY_WEB_ASSETS");
    let dir = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut lookup = String::from("match path {\n");
    if env::var("SPACE_SAFETY_WEB_ASSETS").as_deref() == Ok("1") {
        let source = "src/http/web/replay/clock.rs";
        println!("cargo:rerun-if-changed={source}");
        let wasm = dir.join("clock.wasm");
        assert!(
            Command::new(env::var_os("RUSTC").unwrap())
                .args([
                    "--edition=2024",
                    "--crate-type=cdylib",
                    "--target=wasm32-unknown-unknown",
                    "-Copt-level=z",
                    "-Cpanic=abort",
                    "-Cstrip=symbols",
                    source,
                    "-o"
                ])
                .arg(&wasm)
                .status()
                .unwrap()
                .success(),
            "install wasm32-unknown-unknown"
        );
        assert!(fs::metadata(&wasm).unwrap().len() <= 16384);
        lookup += &format!(
            r#""/viewer/clock.wasm"=>Some(("application/wasm",include_bytes!({wasm:?}))),"#
        );
        let base = Path::new("../public/cesium");
        println!("cargo:rerun-if-changed=../public/cesium/Cesium.js");
        let mut files = vec![
            "Cesium.js".to_owned(),
            "Assets/Images/ion-credit.png".to_owned(),
        ];
        for x in 0..4 {
            for y in 0..2 {
                files.push(format!("Assets/Textures/NaturalEarthII/1/{x}/{y}.jpg"));
            }
        }
        files.sort();
        for rel in files {
            let file = base.join(&rel).canonicalize().unwrap();
            assert!(file.starts_with(base.canonicalize().unwrap()));
            // Cesium 1.146 bundles Knockout's legacy global lookup. Keep CSP strict.
            let file = if rel == "Cesium.js" {
                let code = fs::read_to_string(file).unwrap();
                let output = dir.join("Cesium.js");
                let patched = code.replace(r#"this||(0,eval)("this")"#, "this||globalThis");
                assert!(!patched.contains("(0,eval)"), "review Cesium global lookup");
                fs::write(
                    &output,
                    format!("/* SpaceSafety: use globalThis for CSP compatibility. */\n{patched}"),
                )
                .unwrap();
                output
            } else {
                file
            };
            let mime = if rel.ends_with(".jpg") {
                "image/jpeg"
            } else if rel.ends_with(".png") {
                "image/png"
            } else {
                "text/javascript"
            };
            lookup += &format!(
                "{:?}=>Some(({mime:?},include_bytes!({file:?}))),\n",
                format!("/viewer/{rel}")
            );
        }
    }
    lookup += "_=>None}";
    fs::write(dir.join("replay_assets.rs"), lookup).unwrap();
}

//! Embed dependency provenance without network requests or hard-coded release numbers.
fn main() {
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

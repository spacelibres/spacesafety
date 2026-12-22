use super::*;

const SAMPLE: &str = r#"
[data-theme="dark"] {--navy:var(--text);--text:#fefefe;--color-primary:#112233;--color-planet:#00ccdd;}
[data-theme="light"] {--navy:var(--text);--text:#111111;--color-primary:#223344;--color-planet:#ff0000;}"#;
#[test]
fn every_mode_resolves_its_own_tokens() {
    let check = |s: &str| {
        validate(
            s,
            &Tokens::new(),
            &BTreeSet::from(["--text".into()]),
            &mut None,
        )
    };
    check(SAMPLE).unwrap();
    for bad in [
        SAMPLE.replace("--text:#111111;", "/* --text:#111111; */"),
        SAMPLE.replace("--text:#111111;", "--text:#111111;--text:#222222;"),
        SAMPLE.replace("#111111", "var(--navy)"),
        SAMPLE.replace("#111111", "var(--missing)"),
        SAMPLE.replace("#fefefe", "#112233"),
        SAMPLE.replace("#223344", "var(--text)"),
        SAMPLE.replace("light", "dark"),
        SAMPLE.replace("light", "unused"),
    ] {
        assert!(check(&bad).is_err(), "{bad}")
    }
    let mut expected = None;
    validate(SAMPLE, &Tokens::new(), &BTreeSet::new(), &mut expected).unwrap();
    let changed = SAMPLE.replace("--color-planet:", "--extra:#ffaa11;--color-planet:");
    assert!(validate(&changed, &Tokens::new(), &BTreeSet::new(), &mut expected).is_err());
}
#[test]
fn require_themed_art_and_split_wordmark() {
    let shell = r#"<div className="sidebar-brand">LOGO_MARKS.icon</div>"#;
    let icon = r#"<circle stroke="var(--color-planet)"/><path fill="var(--color-primary)"/>"#;
    let css = ".sky-wordmark {color:var(--navy)} .sky-wordmark>span:last-child {color: var(--color-primary)}";
    brand(shell, icon, css).unwrap();
    assert!(brand(&shell.replace(".icon", ".horizontal"), icon, css).is_err());
    assert!(brand(shell, &icon.replace("--color-planet", "#111111"), css).is_err());
    assert!(brand(shell, icon, &css.replace("--navy", "--color-primary")).is_err());
    let art = r##"<defs><mask fill="white"/></defs><path fill="none" stroke="#000000"/>"##;
    monochrome(art, "#000000").unwrap();
    assert!(monochrome(&art.replace("none", "#ffffff"), "#000000").is_err());
    assert!(monochrome("<svg/>", "#000000").is_err());
}
#[test]
fn scene_and_web_colours_are_not_local_constants() {
    for file in [
        "src/components/cesium/view.ts",
        "app/src/http/web/pages.rs",
        "app/src/http/web/replay/bridge.js",
    ] {
        for bad in ["#001122", "0xAaBbCc", "#abc"] {
            assert!(source(file, bad).is_err())
        }
        source(file, "var(--color-primary)").unwrap();
    }
}

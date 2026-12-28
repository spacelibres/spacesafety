use spacesafety::manifest::Manifest;

fn main() -> spacesafety::Result<()> {
    let raw = "MEME_50001_STARLINK-1_003_Operational_123_UNCLASSIFIED.txt";
    let manifest = Manifest::parse(raw)?;
    let item = manifest.get("STARLINK-1").expect("example entry");
    println!("{} {} {}", item.name, item.norad, item.status);
    Ok(())
}

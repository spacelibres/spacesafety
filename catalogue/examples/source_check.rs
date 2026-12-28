//! Read the checked providers and public reference for one LEO object.
use rusqlite::{Connection, OpenFlags};
use spacesafety_catalogue::{
    Result, leo_ids,
    query::{elements::Reader, identity},
};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("expected SQLite path")?;
    let id = args.next().ok_or("expected NORAD number")?.parse::<u32>()?;
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
    let tx = db.transaction()?;
    let leo = leo_ids(&tx)?;
    let obj = identity(&tx, id)?.ok_or("object not found")?;
    let mut reader = Reader::new(&tx)?;
    let report = reader.read(&obj)?;
    let public = reader.public_reference(&obj)?;
    println!(
        "LEO total {} · NORAD {} · LEO {} · Space-Track {} · Spacebook {} · CelesTrak {}",
        leo.len(),
        id,
        leo.contains(&id),
        report.track.state,
        report.spacebook.state,
        public.state
    );
    Ok(())
}

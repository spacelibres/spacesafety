//! Inspect a two-line catalogue from stdin without propagating or storing it.
use spacesafety_gp::tle::inspect;
use std::io::{self, BufRead};

fn main() -> io::Result<()> {
    let mut lines = io::stdin().lock().lines();
    let mut ordinary = 0_u64;
    let mut xp = 0_u64;
    while let Some(first) = lines.next() {
        let first = first?;
        let second = lines.next().ok_or(io::ErrorKind::UnexpectedEof)??;
        let record = inspect(&first, &second).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid pair {}", ordinary + xp + 1),
            )
        })?;
        match record.ephemeris_type {
            0 => ordinary += 1,
            4 => xp += 1,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    println!("ordinary={ordinary} xp={xp}");
    Ok(())
}

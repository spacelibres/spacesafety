//! Fixed-width NORAD and COSPAR fields common to KeepTrack and Spacebook.
// Space-Track Alpha-5 uses a five-character field and omits I and O.
fn catalogue_number(field: &str) -> Option<u32> {
    if let [prefix, tail @ ..] = field.as_bytes()
        && prefix.is_ascii_uppercase()
        && tail.len() == 4
        && tail.iter().all(u8::is_ascii_digit)
    {
        let offset = b"ABCDEFGHJKLMNPQRSTUVWXYZ"
            .iter()
            .position(|b| b == prefix)?;
        return Some((offset as u32 + 10) * 10_000 + field[1..].parse::<u32>().ok()?);
    }
    let n = field.trim();
    n.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| n.parse().ok())
        .flatten()
        .filter(|n| *n > 0)
}
pub(crate) fn identity(line: &str) -> (Option<u32>, Option<String>) {
    if !line.is_ascii() || !line.starts_with("1 ") {
        return (None, None);
    }
    let id = line.get(2..7).and_then(catalogue_number);
    let cospar = line
        .get(9..line.len().min(17))
        .map(str::trim)
        .filter(|s| {
            (6..=8).contains(&s.len())
                && s[..5].bytes().all(|b| b.is_ascii_digit())
                && s[5..].bytes().all(|b| b.is_ascii_uppercase())
        })
        .map(|s| {
            let year = s[..2].parse::<u32>().expect("two digits");
            format!("{}-{}", year + if year < 57 { 2000 } else { 1900 }, &s[2..])
        });
    (id, cospar)
}

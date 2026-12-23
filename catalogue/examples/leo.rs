//! Count eligible LEO objects and selected whole GP sets, without exporting records.
use spacesafety_catalogue::{Catalogue, Options, Result, Scope};
use std::ops::ControlFlow;

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected an existing SQLite catalogue path")?;
    let db = Catalogue::open(path)?;
    let mut selected = 0u64;
    let summary = db.visit(
        Options {
            scope: Scope::Leo,
            elements: true,
        },
        |entry| {
            if entry
                .elements
                .as_ref()
                .is_some_and(|gp| gp.selected_provider.is_some())
            {
                selected += 1;
            }
            Ok(ControlFlow::Continue(()))
        },
    )?;
    println!("LEO {} · selected GP {}", summary.visited, selected);
    Ok(())
}

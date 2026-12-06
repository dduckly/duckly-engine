//! Developer CLI for duckly. For now a scratch pad that exercises the model crate.

use duckly_model::{Parsed, Warning};

/// Parses years; a bad item becomes a warning instead of failing the whole list.
fn parse_years(raw: &[&str]) -> Parsed<Vec<u32>> {
    let mut years = Vec::new();
    let mut warnings = Vec::new();

    for (i, text) in raw.iter().enumerate() {
        match text.parse::<u32>() {
            Ok(year) => years.push(year),
            Err(e) => warnings.push(Warning::new(
                format!("items[{i}]"),
                format!("not a number: {e}"),
            )),
        }
    }

    Parsed::with_warnings(years, warnings)
}

fn main() {
    let parsed = parse_years(&["1999", "abc", "2010"]);

    println!("parsed: {:?}", parsed.value);
    println!("warnings: {}", parsed.warnings.len());
    for w in &parsed.warnings {
        println!("  {}: {}", w.path, w.message);
    }

    let count = parsed.map(|years| years.len());
    println!("count = {}, clean? {}", count.value, count.is_clean());
}

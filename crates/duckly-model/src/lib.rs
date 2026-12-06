//! Domain types of duckly. No I/O, no async.

/// Name of this crate; a placeholder removed once real types land in step 1.1.
pub const CRATE_NAME: &str = "duckly-model";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_matches_package() {
        assert_eq!(CRATE_NAME, env!("CARGO_PKG_NAME"));
    }
}

//! `Redacted`: the one place that decides how a secret URL may be printed.

use std::fmt;

use url::Url;

/// Shows only `scheme://host[:port]/…`. Path, query, user info and fragment can carry
/// tokens (Stremio addon config lives in the path), so they are never printed.
#[derive(Clone, Copy)]
pub struct Redacted<'a>(pub &'a Url);

impl fmt::Display for Redacted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let url = self.0;
        write!(f, "{}://{}", url.scheme(), url.host_str().unwrap_or("?"))?;
        if let Some(port) = url.port() {
            write!(f, ":{port}")?;
        }
        let has_more = url.path() != "/" || url.query().is_some() || url.fragment().is_some();
        if has_more {
            f.write_str("/…")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Redacted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Redacted({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_everything_after_the_host() -> Result<(), url::ParseError> {
        let url = Url::parse(
            "https://user:pw@host.example.invalid:8443/secret-token/manifest.json?k=v#f",
        )?;
        let shown = format!("{} {:?}", Redacted(&url), Redacted(&url));
        assert_eq!(
            shown,
            "https://host.example.invalid:8443/… Redacted(https://host.example.invalid:8443/…)"
        );
        assert!(!shown.contains("secret") && !shown.contains("pw") && !shown.contains("k=v"));
        let bare = Url::parse("https://host.example.invalid/")?;
        assert_eq!(Redacted(&bare).to_string(), "https://host.example.invalid");
        Ok(())
    }
}

//! The `Range` request header (RFC 9110, section 14), reduced to what video players send.

/// What to answer for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeResult {
    /// The whole body: `200 OK`.
    Full,
    /// Bytes `start..=end` (both inclusive): `206 Partial Content`.
    Partial {
        /// First byte.
        start: u64,
        /// Last byte, inclusive.
        end: u64,
    },
    /// The range starts past the end: `416 Range Not Satisfiable`.
    Unsatisfiable,
}

/// Reads a `Range` header for a body of `len` bytes.
///
/// - No header, an unknown length, or a header that is not a valid byte range: `Full`
///   (the RFC says an invalid range is ignored).
/// - `bytes=a-b`, `bytes=a-`, `bytes=-n` (the last `n` bytes); `b` is clamped to the end.
/// - Several ranges (`bytes=0-1,5-6`): only the first is served.
/// - A range that starts at or after `len`, or `bytes=-0`: `Unsatisfiable`.
pub fn parse_range(header: Option<&str>, len: Option<u64>) -> RangeResult {
    let (Some(header), Some(len)) = (header, len) else {
        return RangeResult::Full;
    };
    let header = header.trim();
    let is_bytes = header
        .get(..6)
        .is_some_and(|unit| unit.eq_ignore_ascii_case("bytes="));
    let Some(spec) = header.get(6..).filter(|_| is_bytes) else {
        return RangeResult::Full;
    };
    let first = spec.split(',').next().unwrap_or_default().trim();
    let Some((from, to)) = first.split_once('-') else {
        return RangeResult::Full;
    };
    let (from, to) = (from.trim(), to.trim());
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());

    if from.is_empty() {
        // Suffix: the last `n` bytes.
        let Some(n) = Some(to)
            .filter(|t| digits(t))
            .and_then(|t| t.parse::<u64>().ok())
        else {
            return RangeResult::Full;
        };
        if n == 0 || len == 0 {
            return RangeResult::Unsatisfiable;
        }
        return RangeResult::Partial {
            start: len.saturating_sub(n),
            end: len - 1,
        };
    }
    let Some(start) = Some(from)
        .filter(|f| digits(f))
        .and_then(|f| f.parse::<u64>().ok())
    else {
        return RangeResult::Full;
    };
    let end = if to.is_empty() {
        None
    } else {
        match Some(to)
            .filter(|t| digits(t))
            .and_then(|t| t.parse::<u64>().ok())
        {
            Some(end) if end >= start => Some(end),
            _ => return RangeResult::Full,
        }
    };
    if start >= len {
        return RangeResult::Unsatisfiable;
    }
    let last = len - 1;
    RangeResult::Partial {
        start,
        end: end.map_or(last, |end| end.min(last)),
    }
}

#[cfg(test)]
mod tests {
    use super::RangeResult::{Full, Partial, Unsatisfiable};
    use super::*;

    fn r(header: &str, len: u64) -> RangeResult {
        parse_range(Some(header), Some(len))
    }

    #[test]
    fn the_forms_players_send() {
        assert_eq!(r("bytes=0-", 100), Partial { start: 0, end: 99 });
        assert_eq!(r("bytes=10-19", 100), Partial { start: 10, end: 19 });
        assert_eq!(r("bytes=90-", 100), Partial { start: 90, end: 99 });
        assert_eq!(r("bytes=-10", 100), Partial { start: 90, end: 99 });
        assert_eq!(r("BYTES= 5 - 6 ", 100), Partial { start: 5, end: 6 });
    }

    #[test]
    fn ends_are_clamped_and_suffixes_capped() {
        assert_eq!(r("bytes=50-1000", 100), Partial { start: 50, end: 99 });
        assert_eq!(r("bytes=-1000", 100), Partial { start: 0, end: 99 });
        assert_eq!(r("bytes=99-99", 100), Partial { start: 99, end: 99 });
    }

    #[test]
    fn ranges_past_the_end_cannot_be_served() {
        assert_eq!(r("bytes=100-", 100), Unsatisfiable);
        assert_eq!(r("bytes=150-200", 100), Unsatisfiable);
        assert_eq!(r("bytes=-0", 100), Unsatisfiable);
        assert_eq!(r("bytes=0-", 0), Unsatisfiable);
        assert_eq!(r("bytes=-5", 0), Unsatisfiable);
    }

    #[test]
    fn invalid_ranges_are_ignored() {
        for header in [
            "",
            "bytes",
            "bytes=",
            "bytes=-",
            "bytes=a-b",
            "bytes=5-4",
            "bytes=+5-",
            "bytes=-+5",
            "items=0-5",
            "bytes 0-5",
            "bytes=0x10-",
            "bytes=18446744073709551616-",
        ] {
            assert_eq!(r(header, 100), Full, "{header:?}");
        }
    }

    #[test]
    fn only_the_first_of_several_ranges_is_served() {
        assert_eq!(r("bytes=0-1, 5-6", 100), Partial { start: 0, end: 1 });
    }

    #[test]
    fn without_a_header_or_a_length_the_whole_body_is_sent() {
        assert_eq!(parse_range(None, Some(100)), Full);
        assert_eq!(parse_range(Some("bytes=0-5"), None), Full);
    }

    /// Property check over every small length and range: a partial answer always lies
    /// inside the body, starts where asked (or at the suffix start) and never panics.
    #[test]
    fn every_partial_answer_lies_inside_the_body() {
        for len in 0..24u64 {
            for a in 0..30u64 {
                for b in 0..30u64 {
                    for header in [
                        format!("bytes={a}-{b}"),
                        format!("bytes={a}-"),
                        format!("bytes=-{b}"),
                    ] {
                        if let Partial { start, end } = r(&header, len) {
                            assert!(start <= end && end < len, "{header} len {len}");
                        }
                    }
                    if a <= b && a < len {
                        assert_eq!(
                            r(&format!("bytes={a}-{b}"), len),
                            Partial {
                                start: a,
                                end: b.min(len - 1)
                            }
                        );
                    }
                }
            }
        }
    }
}

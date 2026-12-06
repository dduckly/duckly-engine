//! Identifier newtypes. Each id is its own type so they cannot be mixed up.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Declares an id backed by a `String`.
macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// Creates an id from anything string-like.
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            /// Borrows the underlying string.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

/// Declares an id backed by a `u64` counter.
macro_rules! numeric_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl $name {
            /// Returns the successor id (wraps on overflow).
            pub fn succ(self) -> Self {
                Self(self.0.wrapping_add(1))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

string_id!(
    /// Identifies a provider, e.g. `stremio:3f9a1c2b` (prefix + short hash of the transport URL).
    ProviderId
);
string_id!(
    /// Stable identifier of a stream candidate: hash of (provider, source, raw name).
    StreamId
);
numeric_id!(
    /// Identifies one request sent to one provider.
    RequestId
);
numeric_id!(
    /// Identifies one live query (search, shelf, meta, ...).
    QueryId
);

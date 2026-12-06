//! Results of tolerant parsing: a value plus the problems found on the way.

use serde::{Deserialize, Serialize};

/// A non-fatal problem found while parsing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    /// Where it happened, e.g. `metas[17].poster`.
    pub path: String,
    /// What was wrong.
    pub message: String,
}

impl Warning {
    /// Creates a warning.
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

/// A parsed value together with the warnings collected while producing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parsed<T> {
    /// The parsed value.
    pub value: T,
    /// Problems that did not stop parsing.
    pub warnings: Vec<Warning>,
}

impl<T> Parsed<T> {
    /// A value with no warnings.
    pub fn clean(value: T) -> Self {
        Self {
            value,
            warnings: Vec::new(),
        }
    }

    /// A value with the given warnings.
    pub fn with_warnings(value: T, warnings: Vec<Warning>) -> Self {
        Self { value, warnings }
    }

    /// Transforms the value and keeps the warnings.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Parsed<U> {
        Parsed {
            value: f(self.value),
            warnings: self.warnings,
        }
    }

    /// True when there are no warnings.
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty()
    }
}

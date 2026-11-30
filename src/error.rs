// SPDX-License-Identifier: MIT OR Apache-2.0
//! The one error the command reports: a message, printed as `lt <command>: <message>`, and exit 2.

use std::fmt;

#[derive(Debug)]
pub struct Error(pub String);

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error(s)
    }
}

impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error(s.to_string())
    }
}

/// Return early with an error built like `format!`.
#[macro_export]
macro_rules! bail {
    ($($t:tt)*) => { return Err($crate::error::Error(format!($($t)*))) };
}

/// An I/O error with the path it happened on.
pub fn io(path: &std::path::Path, e: &std::io::Error) -> Error {
    Error(format!("{}: {e}", path.display()))
}

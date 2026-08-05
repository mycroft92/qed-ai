//! Source locations.

use crate::intern::Symbol;
use std::fmt;

/// A position in a source file. `line == 0` means "unknown".
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Loc {
    pub file: Option<Symbol>,
    pub line: u32,
    pub col: u32,
}

impl Loc {
    pub const UNKNOWN: Loc = Loc {
        file: None,
        line: 0,
        col: 0,
    };

    pub fn new(file: Symbol, line: u32, col: u32) -> Loc {
        Loc {
            file: Some(file),
            line,
            col,
        }
    }

    /// A location with a line and column but no file, for when the file is
    /// implied by the enclosing module.
    pub fn at(line: u32, col: u32) -> Loc {
        Loc {
            file: None,
            line,
            col,
        }
    }

    pub fn is_unknown(&self) -> bool {
        self.line == 0 && self.file.is_none()
    }
}

impl fmt::Display for Loc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.file {
            Some(file) => write!(f, "{file}:{}:{}", self.line, self.col),
            None if self.is_unknown() => f.write_str("<unknown>"),
            None => write!(f, "{}:{}", self.line, self.col),
        }
    }
}

impl fmt::Debug for Loc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

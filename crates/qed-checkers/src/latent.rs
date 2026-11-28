//! What the scalar checkers leave for their callers.
//!
//! A defect whose cause is a parameter is **latent**: nothing in the procedure is
//! wrong until a caller passes the bad value, and then it is **manifest**, at
//! that call. Each scalar checker stores, per procedure, the formals that must
//! not take a bad value and where the harm lands; this module holds the part
//! they share.

use qed_ir::Loc;
use serde::{Deserialize, Serialize};

/// A source position in a form a cache can hold.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Site {
    pub file: Option<String>,
    pub line: u32,
    pub col: u32,
}

impl Site {
    pub fn of(loc: Loc) -> Site {
        Site {
            file: loc.file.map(|file| file.to_string()),
            line: loc.line,
            col: loc.col,
        }
    }

    pub fn loc(&self) -> Loc {
        Loc {
            file: self.file.as_deref().map(qed_ir::Symbol::from),
            line: self.line,
            col: self.col,
        }
    }
}

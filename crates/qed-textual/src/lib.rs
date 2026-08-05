//! The textual syntax for the QED IR.
//!
//! This crate is the contract between frontends and the analyzer. A frontend
//! emits text; everything downstream consumes [`qed_ir::Module`]. Nothing here
//! knows what an analysis is.
//!
//! The syntax is human-writable on purpose: checker tests are written as IR
//! directly rather than by compiling source, so a test says exactly what it
//! means and does not drift when a frontend changes. See `GRAMMAR.md`.
//!
//! Printing is canonical — `print_module(parse_module(text)?) == text` for any
//! `text` already in canonical form, which is what makes the `.qed` files in
//! `tests/ir/` usable as golden files.

pub mod error;
mod lexer;
mod parser;
mod print;

pub use error::{ParseError, Pos};
pub use parser::parse_module;
pub use print::{print_exp, print_module};

/// Parse and re-print, yielding the canonical form of `source`.
pub fn canonicalize(source: &str) -> Result<String, ParseError> {
    Ok(print_module(&parse_module(source)?))
}

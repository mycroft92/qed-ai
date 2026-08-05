//! String interning.
//!
//! Every name in the IR — variables, fields, types, procedures — is a
//! [`Symbol`]: a `u32` index into a process-wide table. Domains therefore
//! compare and hash integers rather than strings, which is what makes the
//! heap domain affordable.
//!
//! Interned strings are leaked deliberately (`Box::leak`). An analyzer's name
//! set is bounded by the program under analysis and lives for the whole run,
//! so reclaiming it buys nothing and costs a lifetime parameter on every type
//! in the IR. The leak is safe, not `unsafe`.

use indexmap::IndexSet;
use std::fmt;
use std::sync::{LazyLock, RwLock};

static SYMBOLS: LazyLock<RwLock<IndexSet<&'static str>>> =
    LazyLock::new(|| RwLock::new(IndexSet::new()));

/// An interned string.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Symbol(u32);

impl Symbol {
    /// Intern `text`, returning the symbol that denotes it.
    pub fn new(text: &str) -> Symbol {
        if let Some(index) = SYMBOLS.read().unwrap().get_index_of(text) {
            return Symbol(index as u32);
        }
        let mut table = SYMBOLS.write().unwrap();
        // Re-check: another thread may have interned `text` between the read
        // and write locks.
        if let Some(index) = table.get_index_of(text) {
            return Symbol(index as u32);
        }
        let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
        Symbol(table.insert_full(leaked).0 as u32)
    }

    /// The text this symbol denotes.
    pub fn as_str(self) -> &'static str {
        SYMBOLS.read().unwrap()[self.0 as usize]
    }

    /// The raw table index. Stable within a single process run only — never
    /// serialize this.
    pub fn index(self) -> u32 {
        self.0
    }
}

impl From<&str> for Symbol {
    fn from(text: &str) -> Symbol {
        Symbol::new(text)
    }
}

impl From<String> for Symbol {
    fn from(text: String) -> Symbol {
        Symbol::new(&text)
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Symbol;

    #[test]
    fn equal_text_interns_to_one_symbol() {
        assert_eq!(Symbol::new("counter"), Symbol::new("counter"));
        assert_ne!(Symbol::new("counter"), Symbol::new("counters"));
    }

    #[test]
    fn round_trips_through_the_table() {
        assert_eq!(Symbol::new("Point::x").as_str(), "Point::x");
    }
}

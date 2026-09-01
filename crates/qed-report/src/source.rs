//! Anchoring findings back to source text.
//!
//! A report is only useful if someone can act on it without knowing anything
//! about the analyzer. That means the finding has to arrive with the code it
//! is about — not a file and a line number the reader has to go and look up,
//! and certainly not IR.
//!
//! So: read the original file, quote the offending line with a couple of lines
//! of context, and point at the column. Every trace step gets the same
//! treatment, because a trace whose steps are bare line numbers is a trace
//! nobody follows.

use qed_ir::{Loc, Node};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Source files, read once and kept.
///
/// A report typically points at the same handful of files many times over, and
/// a file that cannot be read is a normal situation — the IR may have been
/// produced on another machine, or the source may have moved since. That is
/// not an error; it just means the snippet is omitted.
#[derive(Debug, Default)]
pub struct SourceMap {
    files: HashMap<PathBuf, Option<Vec<String>>>,
    /// Directory to resolve relative paths against. The IR records the path
    /// the compiler saw, which is relative to the compile unit's workdir.
    root: Option<PathBuf>,
}

impl SourceMap {
    pub fn new() -> SourceMap {
        SourceMap::default()
    }

    /// Resolve relative source paths against `root`.
    pub fn with_root(root: impl Into<PathBuf>) -> SourceMap {
        SourceMap {
            files: HashMap::new(),
            root: Some(root.into()),
        }
    }

    /// The text of one 1-indexed line, if the file can be read and is long
    /// enough.
    pub fn line(&mut self, loc: &Loc) -> Option<&str> {
        let path = self.resolve(loc)?;
        let lines = self.files.entry(path).or_insert_with_key(|path| {
            std::fs::read_to_string(path)
                .ok()
                .map(|text| text.lines().map(str::to_string).collect())
        });
        let lines = lines.as_ref()?;
        if loc.line == 0 {
            return None;
        }
        lines.get(loc.line as usize - 1).map(String::as_str)
    }

    /// A rendered snippet: `context` lines either side, the offending line
    /// marked, and a caret under the column.
    ///
    /// ```text
    ///    14 |     int scratch = n * 2;
    ///    15 |     scratch = n * 3;
    ///       |     ^ the value stored in `scratch` is never read
    ///    16 |   }
    /// ```
    pub fn snippet(&mut self, loc: &Loc, message: &str, context: u32) -> Option<String> {
        let path = self.resolve(loc)?;
        let lines = self.files.entry(path).or_insert_with_key(|path| {
            std::fs::read_to_string(path)
                .ok()
                .map(|text| text.lines().map(str::to_string).collect())
        });
        let lines = lines.as_ref()?;
        if loc.line == 0 || loc.line as usize > lines.len() {
            return None;
        }

        let target = loc.line as usize;
        let first = target.saturating_sub(context as usize).max(1);
        let last = (target + context as usize).min(lines.len());
        let width = last.to_string().len();

        let mut out = String::new();
        for number in first..=last {
            let text = &lines[number - 1];
            out.push_str(&format!("{number:>width$} | {text}\n"));

            if number == target {
                // Columns are 1-indexed and count bytes as the compiler saw
                // them. Tabs are copied through so the caret lines up in a
                // terminal that renders the source the same way.
                let column = loc.col.max(1) as usize - 1;
                let indent: String = text
                    .chars()
                    .take(column)
                    .map(|c| if c == '\t' { '\t' } else { ' ' })
                    .collect();
                out.push_str(&format!(
                    "{:>width$} | {indent}^ {message}\n",
                    "",
                    width = width
                ));
            }
        }
        Some(out)
    }

    fn resolve(&self, loc: &Loc) -> Option<PathBuf> {
        let file = loc.file?;
        let raw = file.to_string();
        let path = Path::new(&raw);
        if path.is_absolute() {
            return Some(path.to_path_buf());
        }
        Some(match &self.root {
            Some(root) => root.join(path),
            None => path.to_path_buf(),
        })
    }
}

/// Where to anchor a finding about a node's **terminator**.
///
/// A [`Terminator`](qed_ir::Terminator) carries no location of its own — a
/// division inside a `ret`, an index inside a `throw` — so a finding about one
/// has to borrow a location from somewhere. The last instruction of the node is
/// the last thing written before control left it, which is the line a reader
/// expects to be shown; the node's own location is the fallback when the node
/// has no located instruction.
///
/// # Why this lives here and not on `Node`
///
/// Nothing about it is a fact about the IR. It is a *reporting* decision, and
/// the reason for it is a reporting reason: a finding anchored at an unknown
/// location quotes no source, and a finding nobody can locate is worse than one
/// nobody made. CLAUDE.md gives source anchoring to this crate, and design
/// rule 1 keeps judgements like this one out of `qed-ir`.
pub fn node_anchor(node: &Node) -> Loc {
    node.instrs
        .iter()
        .rev()
        .map(|instr| instr.loc())
        .find(|loc| !loc.is_unknown())
        .unwrap_or(node.loc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qed_ir::Symbol;
    use std::io::Write;

    fn fixture(text: &str) -> (tempdir::Dir, PathBuf) {
        let dir = tempdir::Dir::new();
        let path = dir.path().join("sample.c");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        (dir, path)
    }

    /// A minimal scoped temporary directory, so the crate needs no dev
    /// dependency for two tests.
    mod tempdir {
        use std::path::{Path, PathBuf};
        pub struct Dir(PathBuf);
        impl Dir {
            pub fn new() -> Dir {
                let base = std::env::temp_dir().join(format!(
                    "qed-report-{}-{:?}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                std::fs::create_dir_all(&base).unwrap();
                Dir(base)
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    /// A terminator borrows the location of the last **located** instruction,
    /// not simply the last one.
    ///
    /// The copies this replaced took `instrs.last()` and fell straight back to
    /// the node when it had no location. A node ending in metadata the frontend
    /// did not locate is ordinary, and it made the finding unquotable for no
    /// reason — there was a perfectly good line two instructions up.
    #[test]
    fn a_terminator_anchors_to_the_last_located_instruction() {
        use qed_ir::{Instr, Metadata, Node, NodeId, Pvar, Ty};

        let mut node = Node::new(NodeId(0), Symbol::new("entry"));
        node.loc = Loc::UNKNOWN;
        node.instrs.push(Instr::Store {
            lhs: qed_ir::Exp::lvar(Pvar::local("x")),
            ty: Ty::int(true, 32),
            rhs: qed_ir::Exp::int(1),
            loc: Loc::at(7, 3),
        });
        node.instrs.push(Instr::Metadata {
            md: Metadata::VariableLifetimeEnds {
                pvar: Pvar::local("x"),
            },
            loc: Loc::UNKNOWN,
        });

        assert_eq!(node_anchor(&node), Loc::at(7, 3));
    }

    #[test]
    fn a_node_with_no_located_instruction_falls_back_to_itself() {
        use qed_ir::{Node, NodeId};

        let mut node = Node::new(NodeId(0), Symbol::new("entry"));
        node.loc = Loc::at(2, 1);
        assert_eq!(node_anchor(&node), Loc::at(2, 1));
    }

    #[test]
    fn a_snippet_quotes_the_line_and_points_at_the_column() {
        let (_dir, path) = fixture("int a;\nint b = 1;\nint c;\n");
        let loc = Loc::new(Symbol::from(path.to_str().unwrap()), 2, 5);

        let mut map = SourceMap::new();
        let snippet = map.snippet(&loc, "here", 1).expect("file should be read");

        assert!(snippet.contains("int b = 1;"));
        assert!(snippet.contains("int a;"), "context above is missing");
        assert!(snippet.contains("int c;"), "context below is missing");
        assert!(snippet.contains("^ here"));
        // The caret sits under column 5, which is the `b`.
        let caret_line = snippet.lines().find(|l| l.contains('^')).unwrap();
        assert_eq!(
            caret_line.find('^'),
            Some(caret_line.find('|').unwrap() + 2 + 4)
        );
    }

    #[test]
    fn a_missing_file_is_not_an_error() {
        let loc = Loc::new(Symbol::from("/nonexistent/nope.c"), 3, 1);
        let mut map = SourceMap::new();
        assert!(map.snippet(&loc, "here", 1).is_none());
        assert!(map.line(&loc).is_none());
    }

    #[test]
    fn a_line_past_the_end_is_not_an_error() {
        let (_dir, path) = fixture("one\n");
        let loc = Loc::new(Symbol::from(path.to_str().unwrap()), 99, 1);
        let mut map = SourceMap::new();
        assert!(map.snippet(&loc, "here", 1).is_none());
    }
}

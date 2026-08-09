//! Tokenizer for the textual IR.
//!
//! Sigils (`%`, `&`, `@`, `#`, `.`) bind to an immediately adjacent identifier
//! and otherwise lex as operators. See `GRAMMAR.md`.

use crate::error::{ParseError, Pos};
use qed_ir::Symbol;

#[derive(Clone, PartialEq, Debug)]
pub enum Tok {
    /// A bare identifier or keyword.
    Word(Symbol),
    /// `%n0` — an SSA temporary.
    Local(Symbol),
    /// `&x` — a non-global program variable.
    Amp(Symbol),
    /// `@g` — a global variable.
    At(Symbol),
    /// `#b` — a node label.
    Label(Symbol),
    /// `.name` — a directive, annotation, or field selector.
    Dot(Symbol),
    Int(i128),
    Float(f64),
    Str(Symbol),

    LParen,
    RParen,
    LBrace,
    RBrace,
    LBrack,
    RBrack,
    Comma,
    Colon,
    ColonColon,
    Semi,
    Assign,
    /// `->`
    Arrow,
    /// `<-`
    LArrow,
    /// `!`
    Bang,
    Tilde,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Shl,
    Shr,
    BAnd,
    BOr,
    Caret,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Eof,
}

impl Tok {
    /// How this token is written, for error messages.
    pub fn describe(&self) -> String {
        match self {
            Tok::Word(s) => format!("`{s}`"),
            Tok::Local(s) => format!("`%{s}`"),
            Tok::Amp(s) => format!("`&{s}`"),
            Tok::At(s) => format!("`@{s}`"),
            Tok::Label(s) => format!("`#{s}`"),
            Tok::Dot(s) => format!("`.{s}`"),
            Tok::Int(v) => format!("`{v}`"),
            Tok::Float(v) => format!("`{v}`"),
            Tok::Str(s) => format!("string `{s}`"),
            Tok::Eof => "end of input".to_string(),
            other => format!("`{}`", other.punct_text()),
        }
    }

    fn punct_text(&self) -> &'static str {
        match self {
            Tok::LParen => "(",
            Tok::RParen => ")",
            Tok::LBrace => "{",
            Tok::RBrace => "}",
            Tok::LBrack => "[",
            Tok::RBrack => "]",
            Tok::Comma => ",",
            Tok::Colon => ":",
            Tok::ColonColon => "::",
            Tok::Semi => ";",
            Tok::Assign => "=",
            Tok::Arrow => "->",
            Tok::LArrow => "<-",
            Tok::Bang => "!",
            Tok::Tilde => "~",
            Tok::Plus => "+",
            Tok::Minus => "-",
            Tok::Star => "*",
            Tok::Slash => "/",
            Tok::Percent => "%",
            Tok::Shl => "<<",
            Tok::Shr => ">>",
            Tok::BAnd => "&",
            Tok::BOr => "|",
            Tok::Caret => "^",
            Tok::EqEq => "==",
            Tok::BangEq => "!=",
            Tok::Lt => "<",
            Tok::Le => "<=",
            Tok::Gt => ">",
            Tok::Ge => ">=",
            _ => "?",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub pos: Pos,
}

pub fn tokenize(source: &str) -> Result<Vec<Token>, ParseError> {
    Lexer::new(source).run()
}

struct Lexer<'a> {
    chars: Vec<char>,
    at: usize,
    pos: Pos,
    source: &'a str,
}

fn is_word_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

/// `$` is allowed *inside* a word but cannot start one. Itanium manglings of
/// lambdas and other unnamed entities contain it — `_ZZ7counteriENK3$_0clEi` —
/// and a mangled name is exactly what a `Procname`'s disambiguator holds. It is
/// not otherwise meaningful in the grammar, so admitting it costs nothing.
fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Lexer<'a> {
        Lexer {
            chars: source.chars().collect(),
            at: 0,
            pos: Pos { line: 1, col: 1 },
            source,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.at + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        if c == '\n' {
            self.pos.line += 1;
            self.pos.col = 1;
        } else {
            self.pos.col += 1;
        }
        Some(c)
    }

    fn error(&self, pos: Pos, message: impl Into<String>) -> ParseError {
        ParseError::new(pos, message)
    }

    fn run(mut self) -> Result<Vec<Token>, ParseError> {
        let mut tokens = Vec::new();
        loop {
            self.skip_trivia();
            let pos = self.pos;
            let Some(c) = self.peek() else {
                tokens.push(Token { tok: Tok::Eof, pos });
                return Ok(tokens);
            };
            let tok = self.next_token(c, pos)?;
            tokens.push(Token { tok, pos });
        }
    }

    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                _ => return,
            }
        }
    }

    fn next_token(&mut self, c: char, pos: Pos) -> Result<Tok, ParseError> {
        if is_word_start(c) {
            return Ok(Tok::Word(self.word()));
        }
        if c.is_ascii_digit() {
            return self.number(pos);
        }
        match c {
            '%' => Ok(self.sigil(Tok::Local, Tok::Percent)),
            '&' => Ok(self.sigil(Tok::Amp, Tok::BAnd)),
            '@' => {
                self.bump();
                match self.peek() {
                    Some(next) if is_word_start(next) => Ok(Tok::At(self.word())),
                    _ => Err(self.error(pos, "`@` must be followed by a global's name")),
                }
            }
            '#' => {
                self.bump();
                match self.peek() {
                    Some(next) if is_word_start(next) || next.is_ascii_digit() => {
                        Ok(Tok::Label(self.word_or_number()))
                    }
                    _ => Err(self.error(pos, "`#` must be followed by a node label")),
                }
            }
            '.' => {
                self.bump();
                match self.peek() {
                    Some(next) if is_word_start(next) => Ok(Tok::Dot(self.word())),
                    _ => Err(self.error(pos, "`.` must be followed by a name")),
                }
            }
            '"' => self.string(pos),
            _ => self.punct(c, pos),
        }
    }

    /// A sigil that binds only when immediately followed by an identifier.
    fn sigil(&mut self, bound: fn(Symbol) -> Tok, loose: Tok) -> Tok {
        self.bump();
        match self.peek() {
            Some(next) if is_word_start(next) || next.is_ascii_digit() => {
                bound(self.word_or_number())
            }
            _ => loose,
        }
    }

    fn word(&mut self) -> Symbol {
        let start = self.at;
        while self.peek().is_some_and(is_word_char) {
            self.bump();
        }
        Symbol::new(&self.chars[start..self.at].iter().collect::<String>())
    }

    /// Like [`word`](Self::word), but may also start with a digit — node
    /// labels and temporaries such as `#0` and `%1` are common.
    fn word_or_number(&mut self) -> Symbol {
        self.word_allowing_leading_digit()
    }

    fn word_allowing_leading_digit(&mut self) -> Symbol {
        let start = self.at;
        while self.peek().is_some_and(is_word_char) {
            self.bump();
        }
        Symbol::new(&self.chars[start..self.at].iter().collect::<String>())
    }

    fn number(&mut self, pos: Pos) -> Result<Tok, ParseError> {
        let start = self.at;
        if self.peek() == Some('0') && matches!(self.peek_at(1), Some('x') | Some('X')) {
            self.bump();
            self.bump();
            let digits_start = self.at;
            while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                self.bump();
            }
            let text: String = self.chars[digits_start..self.at].iter().collect();
            if text.is_empty() {
                return Err(self.error(pos, "`0x` must be followed by hex digits"));
            }
            return i128::from_str_radix(&text, 16)
                .map(Tok::Int)
                .map_err(|_| self.error(pos, format!("integer literal `0x{text}` is out of range")));
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.bump();
        }
        let mut is_float =
            self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit());
        if is_float {
            self.bump();
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.bump();
            }
        }
        // An exponent: `1e10`, `2.5E-16`, `3e+8`. Only consumed when digits
        // actually follow, so the `e` of an identifier immediately after a
        // number is left alone.
        if matches!(self.peek(), Some('e') | Some('E')) {
            let sign = matches!(self.peek_at(1), Some('+') | Some('-'));
            let digit_at = if sign { 2 } else { 1 };
            if self.peek_at(digit_at).is_some_and(|c| c.is_ascii_digit()) {
                is_float = true;
                self.bump();
                if sign {
                    self.bump();
                }
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.bump();
                }
            }
        }
        let text: String = self.chars[start..self.at].iter().collect();
        if is_float {
            text.parse::<f64>()
                .map(Tok::Float)
                .map_err(|_| self.error(pos, format!("malformed float literal `{text}`")))
        } else {
            text.parse::<i128>()
                .map(Tok::Int)
                .map_err(|_| self.error(pos, format!("integer literal `{text}` is out of range")))
        }
    }

    fn string(&mut self, pos: Pos) -> Result<Tok, ParseError> {
        self.bump();
        let mut text = String::new();
        loop {
            match self.bump() {
                None | Some('\n') => return Err(self.error(pos, "unterminated string literal")),
                Some('"') => return Ok(Tok::Str(Symbol::new(&text))),
                Some('\\') => {
                    let escape_pos = self.pos;
                    match self.bump() {
                        Some('n') => text.push('\n'),
                        Some('t') => text.push('\t'),
                        Some('0') => text.push('\0'),
                        Some('\\') => text.push('\\'),
                        Some('"') => text.push('"'),
                        Some(other) => {
                            return Err(self.error(escape_pos, format!("unknown escape `\\{other}`")));
                        }
                        None => return Err(self.error(pos, "unterminated string literal")),
                    }
                }
                Some(c) => text.push(c),
            }
        }
    }

    fn punct(&mut self, c: char, pos: Pos) -> Result<Tok, ParseError> {
        self.bump();
        let next = self.peek();
        let two = |lexer: &mut Lexer<'a>, tok: Tok| {
            lexer.bump();
            tok
        };
        Ok(match (c, next) {
            (':', Some(':')) => two(self, Tok::ColonColon),
            (':', _) => Tok::Colon,
            ('-', Some('>')) => two(self, Tok::Arrow),
            ('-', _) => Tok::Minus,
            ('<', Some('-')) => two(self, Tok::LArrow),
            ('<', Some('<')) => two(self, Tok::Shl),
            ('<', Some('=')) => two(self, Tok::Le),
            ('<', _) => Tok::Lt,
            ('>', Some('>')) => two(self, Tok::Shr),
            ('>', Some('=')) => two(self, Tok::Ge),
            ('>', _) => Tok::Gt,
            ('=', Some('=')) => two(self, Tok::EqEq),
            ('=', _) => Tok::Assign,
            ('!', Some('=')) => two(self, Tok::BangEq),
            ('!', _) => Tok::Bang,
            ('(', _) => Tok::LParen,
            (')', _) => Tok::RParen,
            ('{', _) => Tok::LBrace,
            ('}', _) => Tok::RBrace,
            ('[', _) => Tok::LBrack,
            (']', _) => Tok::RBrack,
            (',', _) => Tok::Comma,
            (';', _) => Tok::Semi,
            ('~', _) => Tok::Tilde,
            ('+', _) => Tok::Plus,
            ('*', _) => Tok::Star,
            ('/', _) => Tok::Slash,
            ('|', _) => Tok::BOr,
            ('^', _) => Tok::Caret,
            _ => return Err(self.error(pos, format!("unexpected character `{c}`"))),
        })
    }
}

impl Lexer<'_> {
    #[allow(dead_code)]
    fn source(&self) -> &str {
        self.source
    }
}

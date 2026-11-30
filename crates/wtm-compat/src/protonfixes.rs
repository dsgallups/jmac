//! The umu-protonfixes import (ARCHITECTURE §14 "umu-protonfixes import", research 05 §2–§3):
//! `gamefixes-steam/<appid>.py` files become declarative recipes. Nothing is ever executed: a
//! small Python tokenizer and parser read the straight-line subset these files are written in
//! (research 05 counted 87 % straight-line), and anything else is left as a TODO.
//!
//! - **What converts** ([`convert`]): a module of imports, a docstring and `def main()` whose body
//!   is docstrings, `pass`, `log.*(…)` calls and `util.<fn>(literal, …)` calls. Each call maps
//!   onto the recipe schema by research 05's import table ([`map_call`]); a call with no mapping,
//!   or with an argument that is not a literal, becomes a `# TODO(protonfixes):` line and the rest
//!   of the file still converts.
//! - **What does not** ([`Outcome::Todo`]): control flow, assignments, other functions, module
//!   code, or calls to anything but `util`/`log`. A file whose calls all have no mapping is
//!   [`Outcome::Empty`] (no recipe would change anything).
//! - **The result** ([`Draft::to_toml`]) is a **draft** (`draft = true`, decision U4 of
//!   2026-11-09): it is compiled in and linted like any recipe, but it changes nothing (no resolve
//!   layer, no launch) until a run on macOS tests it and its `draft` line is deleted. It is
//!   `rating = "untested"`, keeps the BSD-2 notice and the source file at the pinned commit in
//!   `[sources]`, and is linted before `cargo xtask recipes import-protonfixes` writes it.
//!
//! Self-contained (std only, plus the sibling `vocab` and `winetricks` modules): wtm-compat's
//! `compat-data` filter runs it for xtask.

use crate::{vocab, winetricks};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The upstream repository.
pub const UPSTREAM: &str = "https://github.com/Open-Wine-Components/umu-protonfixes";
/// The licence notice every imported recipe keeps (`[sources] notice`); the full text is in
/// `docs/design/licences.md`.
pub const NOTICE: &str = "Derived from umu-protonfixes (BSD-2-Clause, Copyright (c) 2018, Chris \
Simons; licence text in docs/design/licences.md)";

// ------------------------------------------------------------------------------------------------
// Tokens

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Name(String),
    /// A string literal's value; `dynamic` for f-strings and bytes (not a plain value).
    Str {
        value: String,
        dynamic: bool,
    },
    Num(String),
    Op(String),
    Newline,
    Indent,
    Dedent,
}

/// Tokenizes Python source (the subset protonfixes uses; enough of the real grammar to never
/// misread a string, a comment or an indented block).
fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut indents = vec![0usize];
    let mut depth = 0usize;
    let mut i = 0;
    let mut at_line_start = true;
    while i < chars.len() {
        if at_line_start && depth == 0 {
            // Measure indentation; skip blank and comment-only lines.
            let mut col = 0;
            let mut j = i;
            while let Some(&c) = chars.get(j) {
                match c {
                    ' ' => col += 1,
                    '\t' => col = (col / 8 + 1) * 8,
                    '\x0c' => col = 0,
                    _ => break,
                }
                j += 1;
            }
            match chars.get(j) {
                None => break,
                Some('#') | Some('\n') | Some('\r') => {
                    while chars.get(j).is_some_and(|c| *c != '\n') {
                        j += 1;
                    }
                    i = j + 1;
                    continue;
                }
                Some('\\') if chars.get(j + 1) == Some(&'\n') => {
                    i = j + 2;
                    continue;
                }
                _ => {}
            }
            let top = *indents.last().unwrap_or(&0);
            if col > top {
                indents.push(col);
                toks.push(Tok::Indent);
            } else {
                while col < *indents.last().unwrap_or(&0) {
                    indents.pop();
                    toks.push(Tok::Dedent);
                }
                if col != *indents.last().unwrap_or(&0) {
                    return Err("inconsistent indentation".into());
                }
            }
            i = j;
            at_line_start = false;
            continue;
        }
        let c = chars[i];
        match c {
            '\n' => {
                if depth == 0 {
                    if !matches!(toks.last(), Some(Tok::Newline) | None) {
                        toks.push(Tok::Newline);
                    }
                    at_line_start = true;
                }
                i += 1;
            }
            ' ' | '\t' | '\r' | '\x0c' => i += 1,
            '#' => {
                while chars.get(i).is_some_and(|c| *c != '\n') {
                    i += 1;
                }
            }
            '\\' if chars.get(i + 1) == Some(&'\n') => i += 2,
            '\\' if chars.get(i + 1) == Some(&'\r') && chars.get(i + 2) == Some(&'\n') => i += 3,
            _ if c.is_alphabetic() || c == '_' => {
                let start = i;
                while chars
                    .get(i)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                // String prefixes: r, b, u, f and their pairs.
                let lower = word.to_ascii_lowercase();
                if matches!(chars.get(i), Some('\'') | Some('"'))
                    && matches!(
                        lower.as_str(),
                        "r" | "b" | "u" | "f" | "rb" | "br" | "fr" | "rf"
                    )
                {
                    let (value, next) = string(&chars, i, lower.contains('r'))?;
                    toks.push(Tok::Str {
                        value,
                        dynamic: lower.contains('f') || lower.contains('b'),
                    });
                    i = next;
                } else {
                    toks.push(Tok::Name(word));
                }
            }
            '\'' | '"' => {
                let (value, next) = string(&chars, i, false)?;
                toks.push(Tok::Str {
                    value,
                    dynamic: false,
                });
                i = next;
            }
            _ if c.is_ascii_digit() => {
                let start = i;
                while chars
                    .get(i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
                {
                    i += 1;
                }
                toks.push(Tok::Num(chars[start..i].iter().collect()));
            }
            '(' | '[' | '{' => {
                depth += 1;
                toks.push(Tok::Op(c.to_string()));
                i += 1;
            }
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                toks.push(Tok::Op(c.to_string()));
                i += 1;
            }
            _ => {
                let two: String = chars[i..chars.len().min(i + 2)].iter().collect();
                let three: String = chars[i..chars.len().min(i + 3)].iter().collect();
                let op = if ["**=", "//=", ">>=", "<<=", "..."].contains(&three.as_str()) {
                    three
                } else if [
                    "->", "**", "//", "==", "!=", "<=", ">=", ":=", "+=", "-=", "*=", "/=", "%=",
                    "&=", "|=", "^=", "<<", ">>", "@=",
                ]
                .contains(&two.as_str())
                {
                    two
                } else {
                    c.to_string()
                };
                i += op.chars().count();
                toks.push(Tok::Op(op));
            }
        }
    }
    if !matches!(toks.last(), Some(Tok::Newline) | None) {
        toks.push(Tok::Newline);
    }
    while indents.len() > 1 {
        indents.pop();
        toks.push(Tok::Dedent);
    }
    Ok(toks)
}

/// A string literal starting at `chars[i]` (the quote): its value and the index after it.
fn string(chars: &[char], i: usize, raw: bool) -> Result<(String, usize), String> {
    let q = chars[i];
    let triple = chars.get(i + 1) == Some(&q) && chars.get(i + 2) == Some(&q);
    let mut j = if triple { i + 3 } else { i + 1 };
    let mut out = String::new();
    loop {
        let Some(&c) = chars.get(j) else {
            return Err("an unterminated string".into());
        };
        if triple {
            if c == q && chars.get(j + 1) == Some(&q) && chars.get(j + 2) == Some(&q) {
                return Ok((out, j + 3));
            }
        } else if c == q {
            return Ok((out, j + 1));
        } else if c == '\n' {
            return Err("a newline in a string".into());
        }
        if c == '\\' {
            let Some(&n) = chars.get(j + 1) else {
                return Err("an unterminated string".into());
            };
            if raw {
                out.push('\\');
                out.push(n);
                j += 2;
                continue;
            }
            j += 2;
            match n {
                '\n' => {}
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '0' => out.push('\0'),
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                'x' | 'u' | 'U' => {
                    let len = match n {
                        'x' => 2,
                        'u' => 4,
                        _ => 8,
                    };
                    let hex: String = chars.get(j..j + len).unwrap_or(&[]).iter().collect();
                    let ch = u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .ok_or("a bad escape")?;
                    out.push(ch);
                    j += len;
                }
                // Python keeps an unknown escape as written.
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            continue;
        }
        out.push(c);
        j += 1;
    }
}

// ------------------------------------------------------------------------------------------------
// Syntax

/// An expression of the subset.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Str(String),
    /// An f-string or bytes: not a plain value.
    Dynamic,
    Int(i64),
    Bool(bool),
    None,
    /// `a.b.c`.
    Path(Vec<String>),
    Call {
        func: Vec<String>,
        args: Vec<Expr>,
        kwargs: Vec<(String, Expr)>,
    },
    List(Vec<Expr>),
    /// Anything else (operators, subscripts, comprehensions, …).
    Other,
}

/// A statement of the subset.
#[derive(Debug, Clone, PartialEq)]
enum Stmt {
    /// `import a.b [as c]` / `from a import b [as c], …`: the names it binds and what to.
    Import(Vec<(String, String)>),
    Def {
        name: String,
        body: Vec<Stmt>,
    },
    Expr(Expr),
    Pass,
    /// Something the import does not convert, described (`if`, `assignment`, …).
    Other(String),
}

const COMPOUND: [&str; 9] = [
    "if", "for", "while", "try", "with", "class", "async", "match", "elif",
];
const SIMPLE_KW: [&str; 9] = [
    "return", "raise", "assert", "global", "nonlocal", "del", "yield", "break", "continue",
];

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if o == op)
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if self.is_op(op) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Statements until a `Dedent` (or the end).
    fn block(&mut self) -> Vec<Stmt> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                None => return out,
                Some(Tok::Dedent) => {
                    self.pos += 1;
                    return out;
                }
                Some(Tok::Newline) => self.pos += 1,
                Some(_) => out.push(self.statement()),
            }
        }
    }

    /// Skips to the end of the logical line (and a following indented block).
    fn skip_statement(&mut self) {
        while let Some(t) = self.next() {
            if t == Tok::Newline {
                break;
            }
        }
        if self.peek() == Some(&Tok::Indent) {
            self.pos += 1;
            let _ = self.block();
        }
    }

    fn statement(&mut self) -> Stmt {
        let first = self.peek().cloned();
        match first {
            Some(Tok::Name(ref w)) if w == "pass" => {
                self.pos += 1;
                if self.peek() == Some(&Tok::Newline) {
                    self.pos += 1;
                    Stmt::Pass
                } else {
                    self.skip_statement();
                    Stmt::Other("pass with more on the line".into())
                }
            }
            Some(Tok::Name(ref w)) if w == "import" || w == "from" => self.import(),
            Some(Tok::Name(ref w)) if w == "def" => self.def(),
            Some(Tok::Name(ref w)) if COMPOUND.contains(&w.as_str()) => {
                let w = w.clone();
                self.skip_statement();
                Stmt::Other(format!("`{w}` statement"))
            }
            Some(Tok::Name(ref w)) if SIMPLE_KW.contains(&w.as_str()) || w == "lambda" => {
                let w = w.clone();
                self.skip_statement();
                Stmt::Other(format!("`{w}` statement"))
            }
            Some(Tok::Op(ref o)) if o == "@" => {
                self.skip_statement();
                Stmt::Other("decorator".into())
            }
            _ => {
                let start = self.pos;
                let e = self.expr();
                match self.peek() {
                    Some(Tok::Newline) => {
                        self.pos += 1;
                        Stmt::Expr(e)
                    }
                    Some(Tok::Op(o)) if o == "=" || o.ends_with('=') && o.len() > 1 => {
                        self.pos = start;
                        self.skip_statement();
                        Stmt::Other("assignment".into())
                    }
                    Some(Tok::Op(o)) if o == ":" => {
                        self.pos = start;
                        self.skip_statement();
                        Stmt::Other("annotated assignment".into())
                    }
                    _ => {
                        self.pos = start;
                        self.skip_statement();
                        Stmt::Other("expression".into())
                    }
                }
            }
        }
    }

    fn dotted(&mut self) -> Option<String> {
        let mut parts = Vec::new();
        // Relative imports: `from . import util`, `from .. import util`.
        while self.eat_op(".") {
            parts.push(String::new());
        }
        if self.is_op("...") {
            self.pos += 1;
            parts.extend([String::new(), String::new(), String::new()]);
        }
        if let Some(Tok::Name(n)) = self.peek().cloned()
            && n != "import"
        {
            self.pos += 1;
            parts.push(n);
            while self.eat_op(".") {
                match self.next() {
                    Some(Tok::Name(n)) => parts.push(n),
                    _ => return None,
                }
            }
        }
        (!parts.is_empty()).then(|| parts.join("."))
    }

    fn import(&mut self) -> Stmt {
        let start = self.pos;
        let Some(Tok::Name(kw)) = self.next() else {
            self.pos = start;
            self.skip_statement();
            return Stmt::Other("import".into());
        };
        let mut binds = Vec::new();
        let ok = if kw == "import" {
            loop {
                let Some(m) = self.dotted() else { break false };
                let bound = if self.peek() == Some(&Tok::Name("as".into())) {
                    self.pos += 1;
                    match self.next() {
                        Some(Tok::Name(a)) => a,
                        _ => break false,
                    }
                } else {
                    m.split('.').next().unwrap_or("").to_owned()
                };
                binds.push((bound, m));
                if !self.eat_op(",") {
                    break self.peek() == Some(&Tok::Newline);
                }
            }
        } else {
            match (self.dotted(), self.next()) {
                (Some(m), Some(Tok::Name(i))) if i == "import" => {
                    let paren = self.eat_op("(");
                    loop {
                        let Some(Tok::Name(n)) = self.next() else {
                            break false;
                        };
                        let bound = if self.peek() == Some(&Tok::Name("as".into())) {
                            self.pos += 1;
                            match self.next() {
                                Some(Tok::Name(a)) => a,
                                _ => break false,
                            }
                        } else {
                            n.clone()
                        };
                        binds.push((bound, format!("{m}.{n}")));
                        if !self.eat_op(",") {
                            if paren && !self.eat_op(")") {
                                break false;
                            }
                            break self.peek() == Some(&Tok::Newline);
                        }
                        if paren && self.eat_op(")") {
                            break self.peek() == Some(&Tok::Newline);
                        }
                    }
                }
                _ => false,
            }
        };
        if ok {
            self.pos += 1; // the Newline
            Stmt::Import(binds)
        } else {
            self.pos = start;
            self.skip_statement();
            Stmt::Other("an import the reader does not follow".into())
        }
    }

    fn def(&mut self) -> Stmt {
        self.pos += 1;
        let Some(Tok::Name(name)) = self.next() else {
            self.skip_statement();
            return Stmt::Other("def".into());
        };
        // Skip the parameters and any annotation up to the `:` at depth 0.
        let mut depth = 0i32;
        loop {
            match self.next() {
                Some(Tok::Op(o)) if o == "(" || o == "[" || o == "{" => depth += 1,
                Some(Tok::Op(o)) if o == ")" || o == "]" || o == "}" => depth -= 1,
                Some(Tok::Op(o)) if o == ":" && depth == 0 => break,
                Some(Tok::Newline) | None => {
                    return Stmt::Other(format!("def {name}"));
                }
                _ => {}
            }
        }
        if self.peek() == Some(&Tok::Newline) {
            self.pos += 1;
            if self.peek() == Some(&Tok::Indent) {
                self.pos += 1;
                let body = self.block();
                return Stmt::Def { name, body };
            }
            return Stmt::Other(format!("def {name} without a body"));
        }
        // A one-line body: `def main(): pass`.
        let body = vec![self.statement()];
        Stmt::Def { name, body }
    }

    fn expr(&mut self) -> Expr {
        let e = self.primary();
        // Anything binding further (operators, subscripts) makes it `Other`.
        match self.peek() {
            Some(Tok::Newline) | None => e,
            Some(Tok::Op(o)) if [",", ")", "]", "}", "=", ":"].contains(&o.as_str()) => e,
            Some(Tok::Op(o))
                if o.ends_with('=')
                    && o.len() == 2
                    && o != "=="
                    && o != "!="
                    && o != "<="
                    && o != ">=" =>
            {
                e
            }
            _ => {
                self.skip_expr();
                Expr::Other
            }
        }
    }

    /// Skips the rest of an expression: to a `,`, closing bracket or the line's end at depth 0.
    fn skip_expr(&mut self) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match t {
                Tok::Newline if depth == 0 => return,
                Tok::Op(o) if (o == "," || o == ")" || o == "]" || o == "}") && depth == 0 => {
                    return;
                }
                Tok::Op(o) if o == "(" || o == "[" || o == "{" => depth += 1,
                Tok::Op(o) if o == ")" || o == "]" || o == "}" => depth -= 1,
                Tok::Newline => {}
                _ => {}
            }
            self.pos += 1;
        }
    }

    fn primary(&mut self) -> Expr {
        match self.next() {
            Some(Tok::Str { value, dynamic }) => {
                let mut v = value;
                let mut dyn_ = dynamic;
                // Adjacent literals concatenate.
                while let Some(Tok::Str { value, dynamic }) = self.peek().cloned() {
                    self.pos += 1;
                    v.push_str(&value);
                    dyn_ |= dynamic;
                }
                if dyn_ { Expr::Dynamic } else { Expr::Str(v) }
            }
            Some(Tok::Num(n)) => parse_int(&n).map_or(Expr::Other, Expr::Int),
            Some(Tok::Op(o)) if o == "-" => match self.next() {
                Some(Tok::Num(n)) => parse_int(&n).map_or(Expr::Other, |v| Expr::Int(-v)),
                _ => Expr::Other,
            },
            Some(Tok::Name(n)) if n == "True" => Expr::Bool(true),
            Some(Tok::Name(n)) if n == "False" => Expr::Bool(false),
            Some(Tok::Name(n)) if n == "None" => Expr::None,
            Some(Tok::Name(n)) => {
                let mut path = vec![n];
                while self.is_op(".") {
                    self.pos += 1;
                    match self.next() {
                        Some(Tok::Name(n)) => path.push(n),
                        _ => return Expr::Other,
                    }
                }
                if self.eat_op("(") {
                    let mut args = Vec::new();
                    let mut kwargs = Vec::new();
                    loop {
                        if self.eat_op(")") {
                            break;
                        }
                        if let (Some(Tok::Name(k)), Some(Tok::Op(eq))) = (
                            self.toks.get(self.pos).cloned(),
                            self.toks.get(self.pos + 1).cloned(),
                        ) && eq == "="
                        {
                            self.pos += 2;
                            kwargs.push((k, self.expr()));
                        } else if self.is_op("*") || self.is_op("**") {
                            self.skip_expr();
                            args.push(Expr::Other);
                        } else {
                            args.push(self.expr());
                        }
                        if !self.eat_op(",") {
                            if !self.eat_op(")") {
                                self.skip_expr();
                                let _ = self.eat_op(")");
                                return Expr::Other;
                            }
                            break;
                        }
                    }
                    Expr::Call {
                        func: path,
                        args,
                        kwargs,
                    }
                } else {
                    Expr::Path(path)
                }
            }
            Some(Tok::Op(o)) if o == "[" || o == "(" => {
                let close = if o == "[" { "]" } else { ")" };
                let mut items = Vec::new();
                loop {
                    if self.eat_op(close) {
                        break;
                    }
                    items.push(self.expr());
                    if !self.eat_op(",") {
                        if !self.eat_op(close) {
                            self.skip_expr();
                            let _ = self.eat_op(close);
                            return Expr::Other;
                        }
                        break;
                    }
                }
                Expr::List(items)
            }
            _ => {
                self.pos = self.pos.saturating_sub(1);
                self.skip_expr();
                Expr::Other
            }
        }
    }
}

fn parse_int(n: &str) -> Option<i64> {
    let n = n.replace('_', "");
    if let Some(h) = n.strip_prefix("0x").or_else(|| n.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).ok();
    }
    n.parse().ok()
}

fn parse(src: &str) -> Result<Vec<Stmt>, String> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, pos: 0 };
    let mut out = Vec::new();
    loop {
        match p.peek() {
            None => return Ok(out),
            Some(Tok::Newline) | Some(Tok::Dedent) => p.pos += 1,
            Some(Tok::Indent) => return Err("unexpected indentation".into()),
            Some(_) => out.push(p.statement()),
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Conversion

/// One file to convert.
#[derive(Debug, Clone)]
pub struct Input<'a> {
    pub appid: u32,
    /// `gamefixes-steam/<appid>.py`.
    pub rel: &'a str,
    pub text: &'a str,
    /// Appids whose file is a symlink to this one (protonfixes' aliases).
    pub aliases: Vec<u32>,
    /// The pinned commit.
    pub commit: &'a str,
}

/// A registry row of a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegRow {
    pub key: String,
    pub name: String,
    pub kind: &'static str,
    pub value: String,
}

/// A file edit of a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRow {
    pub path: String,
    pub section: Option<String>,
    pub key: String,
    pub value: String,
}

/// A converted recipe, before rendering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub appids: Vec<u32>,
    pub id: String,
    pub title: String,
    pub rel: String,
    pub commit: String,
    /// `main()`'s docstring, kept as a comment (it describes the Linux fix, not a macOS issue).
    pub notes: Option<String>,
    pub verbs: Vec<String>,
    pub windows_version: Option<String>,
    pub sync_server: bool,
    pub cpu_topology: Option<String>,
    pub env: BTreeMap<String, String>,
    pub env_unset: Vec<String>,
    pub dlls: BTreeMap<String, String>,
    pub args: Vec<String>,
    pub replace_exe: BTreeMap<String, String>,
    pub registry: Vec<RegRow>,
    pub edits: Vec<EditRow>,
    pub flags: Vec<String>,
    /// One line per call or argument that did not convert.
    pub todos: Vec<String>,
    /// Calls that were read and need nothing on macOS (`disable_fsync`).
    pub ignored: Vec<String>,
}

impl Draft {
    /// Whether it sets anything (a recipe that sets nothing is not written).
    pub fn sets_anything(&self) -> bool {
        !(self.verbs.is_empty()
            && self.windows_version.is_none()
            && !self.sync_server
            && self.cpu_topology.is_none()
            && self.env.is_empty()
            && self.env_unset.is_empty()
            && self.dlls.is_empty()
            && self.args.is_empty()
            && self.replace_exe.is_empty()
            && self.registry.is_empty()
            && self.edits.is_empty()
            && self.flags.is_empty())
    }

    /// The recipe file `recipes/steam/<appid>.toml` at revision `rev`.
    pub fn to_toml(&self, rev: u32) -> String {
        let mut s = String::new();
        let main = self.appids.first().copied().unwrap_or(0);
        let short: String = self.commit.chars().take(8).collect();
        let _ = writeln!(
            s,
            "# Imported from umu-protonfixes {} at {short} by\n\
             # `cargo xtask recipes import-protonfixes` (BSD-2-Clause, see [sources] notice). Linux\n\
             # and Proton fixes never ran on macOS, so this is a draft: it changes nothing until a\n\
             # run tests it. To promote it, add that run's [[tested]] row and delete `draft = true`\n\
             # (recipes/README.md). A re-import replaces this file only while it is a draft.",
            self.rel
        );
        if let Some(n) = &self.notes {
            let _ = writeln!(s, "# protonfixes says: {}", one_line(n));
        }
        for t in &self.todos {
            let _ = writeln!(s, "# TODO(protonfixes): {}", one_line(t));
        }
        for t in &self.ignored {
            let _ = writeln!(s, "# Not needed on macOS: {}", one_line(t));
        }
        let _ = writeln!(s, "schema = 1");
        let _ = writeln!(s, "id = {}", q(&self.id));
        let _ = writeln!(s, "title = {}", q(&self.title));
        let _ = writeln!(s, "license = \"CC0-1.0\"");
        let _ = writeln!(s, "rev = {rev}");
        let _ = writeln!(s, "draft = true");
        let _ = writeln!(s, "rating = \"untested\"");
        let _ = writeln!(s, "\n[match]");
        let ids: Vec<String> = self.appids.iter().map(u32::to_string).collect();
        let _ = writeln!(s, "steam_appids = [{}]", ids.join(", "));
        if self.windows_version.is_some() || self.sync_server || self.cpu_topology.is_some() {
            let _ = writeln!(s, "\n[runtime]");
            if let Some(v) = &self.windows_version {
                let _ = writeln!(s, "windows_version = {}", q(v));
            }
            if self.sync_server {
                let _ = writeln!(s, "sync = \"server\"");
            }
            if let Some(t) = &self.cpu_topology {
                let _ = writeln!(s, "cpu_topology = {}", q(t));
            }
        }
        if !self.env.is_empty() || !self.env_unset.is_empty() {
            let _ = writeln!(s, "\n[env]");
            for (k, v) in &self.env {
                let _ = writeln!(s, "{} = {}", key(k), q(v));
            }
            if !self.env_unset.is_empty() {
                let _ = writeln!(s, "env_unset = {}", list(&self.env_unset));
            }
        }
        if !self.dlls.is_empty() {
            let _ = writeln!(s, "\n[dll_overrides]");
            for (k, v) in &self.dlls {
                let _ = writeln!(s, "{} = {}", key(k), q(v));
            }
        }
        if !self.verbs.is_empty() {
            let _ = writeln!(s, "\n[winetricks]\nverbs = {}", list(&self.verbs));
        }
        for r in &self.registry {
            let _ = writeln!(
                s,
                "\n[[registry]]\nkey = {}\nname = {}\ntype = {}\nvalue = {}",
                q(&r.key),
                q(&r.name),
                q(r.kind),
                q(&r.value)
            );
        }
        for e in &self.edits {
            let _ = writeln!(
                s,
                "\n[[file_edit]]\npath = {}\nformat = \"ini\"",
                q(&e.path)
            );
            if let Some(sec) = &e.section {
                let _ = writeln!(s, "section = {}", q(sec));
            }
            let _ = writeln!(s, "key = {}\nvalue = {}", q(&e.key), q(&e.value));
        }
        if !self.args.is_empty() || !self.replace_exe.is_empty() {
            let _ = writeln!(s, "\n[launch]");
            if !self.args.is_empty() {
                let _ = writeln!(s, "args = {}", list(&self.args));
            }
            if !self.replace_exe.is_empty() {
                let pairs: Vec<String> = self
                    .replace_exe
                    .iter()
                    .map(|(k, v)| format!("{} = {}", q(k), q(v)))
                    .collect();
                let _ = writeln!(s, "replace_exe = {{ {} }}", pairs.join(", "));
            }
        }
        if !self.flags.is_empty() {
            let _ = writeln!(s, "\n[known_issues]\nflags = {}", list(&self.flags));
        }
        let _ = writeln!(s, "\n[sources]");
        let _ = writeln!(s, "protondb = \"https://www.protondb.com/app/{main}\"");
        let _ = writeln!(
            s,
            "protonfixes = {}",
            q(&format!("{}@{}", self.rel, self.commit))
        );
        let _ = writeln!(s, "notice = {}", q(NOTICE));
        s
    }
}

/// What became of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Recipe(Box<Draft>),
    /// Not straight-line: left for a person.
    Todo {
        appid: u32,
        rel: String,
        reason: String,
    },
    /// Converted, but nothing in it applies on macOS.
    Empty {
        appid: u32,
        rel: String,
        todos: Vec<String>,
    },
}

/// Converts one file. `taken` holds the recipe ids already in use (a clash appends the appid).
pub fn convert(input: &Input<'_>, taken: &BTreeSet<String>) -> Outcome {
    let todo = |reason: String| Outcome::Todo {
        appid: input.appid,
        rel: input.rel.to_owned(),
        reason,
    };
    let stmts = match parse(input.text) {
        Ok(s) => s,
        Err(e) => return todo(format!("does not tokenize: {e}")),
    };
    let mut doc = None;
    let mut util_names: BTreeSet<String> = BTreeSet::new();
    let mut log_names: BTreeSet<String> = BTreeSet::new();
    let mut main = None;
    for (i, s) in stmts.iter().enumerate() {
        match s {
            Stmt::Expr(Expr::Str(d)) if i == 0 => doc = Some(d.clone()),
            Stmt::Expr(Expr::Str(_)) => {}
            Stmt::Import(binds) => {
                for (bound, module) in binds {
                    match module.trim_start_matches('.') {
                        "protonfixes.util" | "util" => {
                            util_names.insert(bound.clone());
                        }
                        "protonfixes.logger.log" | "logger.log" => {
                            log_names.insert(bound.clone());
                        }
                        _ => {}
                    }
                }
            }
            Stmt::Def { name, body } if name == "main" && main.is_none() => main = Some(body),
            Stmt::Def { name, .. } => return todo(format!("defines `{name}()` besides main")),
            Stmt::Pass => {}
            Stmt::Expr(_) => return todo("module-level code".into()),
            Stmt::Other(what) => return todo(format!("module level: {what}")),
        }
    }
    let Some(body) = main else {
        return todo("no main()".into());
    };
    let mut d = Draft {
        appids: std::iter::once(input.appid)
            .chain(input.aliases.iter().copied())
            .collect(),
        rel: input.rel.to_owned(),
        commit: input.commit.to_owned(),
        ..Draft::default()
    };
    d.appids.sort_unstable();
    d.appids.dedup();
    // `appids[0]` is the file's own appid first in matching, but sorted for stable output; the
    // ProtonDB URL names the file's own appid.
    d.appids.retain(|a| *a != input.appid);
    d.appids.insert(0, input.appid);
    for (i, s) in body.iter().enumerate() {
        match s {
            Stmt::Expr(Expr::Str(doc)) if i == 0 => d.notes = Some(one_line(doc)),
            Stmt::Expr(Expr::Str(_)) | Stmt::Pass => {}
            Stmt::Expr(Expr::Call { func, args, kwargs }) => {
                let (head, rest) = match func.split_first() {
                    Some((h, r)) => (h.as_str(), r),
                    None => continue,
                };
                if log_names.contains(head) {
                    continue;
                }
                if !util_names.contains(head) || rest.len() != 1 {
                    return todo(format!("main() calls `{}`", func.join(".")));
                }
                map_call(&mut d, &rest[0], args, kwargs);
            }
            Stmt::Expr(_) => return todo("main(): an expression that is not a call".into()),
            Stmt::Other(what) => return todo(format!("main(): {what}")),
            Stmt::Def { name, .. } => return todo(format!("main() defines `{name}()`")),
            Stmt::Import(_) => return todo("main(): an import".into()),
        }
    }
    d.title = title_of(doc.as_deref(), input.appid);
    let base = slug(&d.title);
    d.id = if base.is_empty() {
        format!("steam-{}", input.appid)
    } else if taken.contains(&base) {
        format!("{base}-{}", input.appid)
    } else {
        base
    };
    if !d.sets_anything() {
        return Outcome::Empty {
            appid: input.appid,
            rel: input.rel.to_owned(),
            todos: d.todos,
        };
    }
    Outcome::Recipe(Box::new(d))
}

/// A literal string argument.
fn arg_str<'a>(
    args: &'a [Expr],
    kwargs: &'a [(String, Expr)],
    i: usize,
    name: &str,
) -> Option<&'a str> {
    let e = args
        .get(i)
        .or_else(|| kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v))?;
    match e {
        Expr::Str(s) => Some(s.as_str()),
        _ => None,
    }
}

fn arg<'a>(
    args: &'a [Expr],
    kwargs: &'a [(String, Expr)],
    i: usize,
    name: &str,
) -> Option<&'a Expr> {
    args.get(i)
        .or_else(|| kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v))
}

/// The call as written (for TODO lines): `util.f('a', …)`.
fn show(f: &str, args: &[Expr], kwargs: &[(String, Expr)]) -> String {
    let one = |e: &Expr| match e {
        Expr::Str(s) => format!("{s:?}"),
        Expr::Int(n) => n.to_string(),
        Expr::Bool(b) => {
            if *b {
                "True".into()
            } else {
                "False".into()
            }
        }
        Expr::None => "None".into(),
        Expr::Path(p) => p.join("."),
        _ => "…".into(),
    };
    let mut parts: Vec<String> = args.iter().map(one).collect();
    parts.extend(kwargs.iter().map(|(k, v)| format!("{k}={}", one(v))));
    let s = format!("util.{f}({})", parts.join(", "));
    if s.chars().count() > 140 {
        let cut: String = s.chars().take(137).collect();
        format!("{cut}…")
    } else {
        s
    }
}

/// Environment variables that only mean something on Linux or to Proton itself.
fn linux_only(k: &str) -> bool {
    const PREFIXES: [&str; 13] = [
        "PROTON_",
        "__GL_",
        "PULSE_",
        "MESA_",
        "RADV_",
        "AMD_",
        "DRI_",
        "LIBGL_",
        "STAGING_",
        "WINEFSYNC",
        "STEAM_",
        "SteamDeck",
        "vblank_mode",
    ];
    PREFIXES.iter().any(|p| k.starts_with(p)) || k == "WINE_FULLSCREEN_FSR"
}

/// Maps one `util.<f>(…)` call onto the draft (research 05 §3 "Import mapping").
pub fn map_call(d: &mut Draft, f: &str, args: &[Expr], kwargs: &[(String, Expr)]) {
    let shown = show(f, args, kwargs);
    let todo = |d: &mut Draft, why: &str| d.todos.push(format!("{shown}: {why}"));
    match f {
        "protontricks" => {
            let Some(verb) = arg_str(args, kwargs, 0, "verb") else {
                return todo(d, "the verb is not a literal");
            };
            if winetricks::allowed(verb) {
                if !d.verbs.iter().any(|v| v == verb) {
                    d.verbs.push(verb.to_owned());
                }
            } else if vocab::WINDOWS_VERSIONS.contains(&verb) {
                d.windows_version = Some(verb.to_owned());
            } else {
                let why = winetricks::refusal(verb).unwrap_or_default();
                todo(d, &why);
            }
        }
        "set_environment" => {
            let (Some(k), Some(v)) = (
                arg_str(args, kwargs, 0, "envvar"),
                arg_str(args, kwargs, 1, "value"),
            ) else {
                return todo(d, "the name or value is not a literal");
            };
            match k {
                "WINEDLLOVERRIDES" => {
                    if !dll_override_list(d, v) {
                        todo(d, "an override list the import does not read");
                    }
                }
                "PROTON_NO_ESYNC" | "PROTON_NO_FSYNC" if v != "0" && !v.is_empty() => {
                    if k == "PROTON_NO_ESYNC" {
                        d.sync_server = true;
                    } else {
                        d.ignored.push(format!("{shown} (fsync is Linux-only)"));
                    }
                }
                _ if linux_only(k) => todo(d, "a Linux or Proton-only variable"),
                _ if !vocab::is_env_key(k) => todo(d, "not a variable name"),
                _ => match vocab::env_reserved(k) {
                    Some(why) => todo(d, why),
                    None => {
                        d.env.insert(k.to_owned(), v.to_owned());
                    }
                },
            }
        }
        "del_environment" => {
            let Some(k) = arg_str(args, kwargs, 0, "envvar") else {
                return todo(d, "the name is not a literal");
            };
            if linux_only(k) {
                d.ignored.push(format!("{shown} (Linux or Proton-only)"));
            } else if !vocab::is_env_key(k) {
                todo(d, "not a variable name");
            } else if let Some(why) = vocab::env_reserved(k) {
                todo(d, why);
            } else if !d.env_unset.iter().any(|x| x == k) {
                d.env_unset.push(k.to_owned());
            }
        }
        "winedll_override" | "wineexe_override" => {
            let Some(name) = arg_str(
                args,
                kwargs,
                0,
                if f == "winedll_override" {
                    "dll"
                } else {
                    "exe"
                },
            ) else {
                return todo(d, "the DLL is not a literal");
            };
            let Some(mode) = arg(args, kwargs, 1, "dtype").and_then(override_mode) else {
                return todo(d, "an override order the import does not read");
            };
            let mut name = name.trim().to_ascii_lowercase();
            if f == "winedll_override" {
                if let Some(n) = name.strip_suffix(".dll") {
                    name = n.to_owned();
                }
            } else if !name.ends_with(".exe") {
                name.push_str(".exe");
            }
            if !dll_name_ok(&name) {
                return todo(d, "not a DLL name");
            }
            if vocab::LOCKED_DLLS.contains(&name.as_str()) {
                return todo(d, "the planner locks this override");
            }
            d.dlls.insert(name, mode.to_owned());
        }
        "disable_nvapi" => {
            for dll in [
                "nvapi",
                "nvapi64",
                "nvcuda",
                "nvcuvid",
                "nvencodeapi",
                "nvencodeapi64",
            ] {
                d.dlls.insert(dll.to_owned(), "disabled".to_owned());
            }
        }
        "disable_esync" => d.sync_server = true,
        "disable_fsync" | "disable_ntsync" => {
            d.ignored
                .push(format!("{shown} (a Linux-only sync primitive)"));
        }
        "append_argument" => {
            let Some(a) = arg_str(args, kwargs, 0, "argument") else {
                return todo(d, "the argument is not a literal");
            };
            if vocab::FORBIDDEN_ARGS.contains(&a) || a.is_empty() {
                return todo(d, "an argument no recipe may pass");
            }
            d.args.push(a.to_owned());
        }
        "replace_command" => {
            let (Some(from), Some(to)) = (
                arg_str(args, kwargs, 0, "orig"),
                arg_str(args, kwargs, 1, "repl"),
            ) else {
                return todo(d, "the patterns are not literals");
            };
            if args.len() > 2 || !kwargs.is_empty() {
                return todo(d, "match flags");
            }
            match (exe_name(from), exe_name(to)) {
                (Some(a), Some(b)) if !a.eq_ignore_ascii_case(&b) => {
                    d.replace_exe.insert(a, b);
                }
                _ => todo(
                    d,
                    "a pattern that is not one exe name (launch.replace_exe maps file names)",
                ),
            }
        }
        "regedit_add" => {
            let folder = arg_str(args, kwargs, 0, "folder");
            let name = arg_str(args, kwargs, 1, "name");
            let typ = arg_str(args, kwargs, 2, "typ");
            let value = arg_str(args, kwargs, 3, "value");
            if arg(args, kwargs, 4, "arch").is_some_and(|a| *a == Expr::Bool(true)) {
                return todo(d, "a 64-bit-view write (/reg:64)");
            }
            let (Some(folder), Some(name), Some(typ), Some(value)) = (folder, name, typ, value)
            else {
                return todo(
                    d,
                    "creates a key without a value, or a value that is not a literal",
                );
            };
            let kind = match typ.to_ascii_uppercase().as_str() {
                "REG_SZ" => "sz",
                "REG_EXPAND_SZ" => "expand_sz",
                "REG_DWORD" => "dword",
                "REG_QWORD" => "qword",
                _ => return todo(d, "a value type the import does not convert"),
            };
            let key = folder.replace('/', "\\");
            if reserved_reg(&key, name) {
                return todo(d, "a value another recipe key owns");
            }
            if matches!(kind, "dword" | "qword") && int_text(value).is_none() {
                return todo(d, "a number that does not parse");
            }
            d.registry.push(RegRow {
                key,
                name: name.to_owned(),
                kind,
                value: value.to_owned(),
            });
        }
        "set_cpu_topology_limit" | "set_cpu_topology" => match arg(args, kwargs, 0, "core_limit")
            .or_else(|| arg(args, kwargs, 0, "core_count"))
        {
            Some(Expr::Int(n)) if (1..=64).contains(n) => {
                let cpus: Vec<String> = (0..*n).map(|c| c.to_string()).collect();
                d.cpu_topology = Some(format!("{n}:{}", cpus.join(",")));
            }
            _ => todo(d, "a core count that is not a literal in 1..=64"),
        },
        "set_ini_options" => ini_options(d, &shown, args, kwargs),
        "install_eac_runtime" => {
            push_flag(d, "anticheat-eac");
            d.todos.push(format!(
                "{shown}: Proton's EAC runtime has no macOS counterpart (flagged anticheat-eac)"
            ));
        }
        "install_battleye_runtime" => {
            push_flag(d, "anticheat-battleye");
            d.todos.push(format!(
                "{shown}: Proton's BattlEye runtime has no macOS counterpart (flagged \
                 anticheat-battleye)"
            ));
        }
        _ => todo(d, "no recipe form for this call"),
    }
}

fn push_flag(d: &mut Draft, f: &str) {
    if !d.flags.iter().any(|x| x == f) {
        d.flags.push(f.to_owned());
    }
}

/// `util.OverrideOrder.X` or its string value, as a `[dll_overrides]` mode.
fn override_mode(e: &Expr) -> Option<&'static str> {
    let v = match e {
        Expr::Path(p) if p.len() >= 2 && p[p.len() - 2] == "OverrideOrder" => {
            match p.last().map(String::as_str) {
                Some("NATIVE") => "n",
                Some("BUILTIN") => "b",
                Some("NATIVE_BUILTIN") => "n,b",
                Some("BUILTIN_NATIVE") => "b,n",
                Some("DISABLED") => "",
                _ => return None,
            }
        }
        Expr::Str(s) => s.as_str(),
        _ => return None,
    };
    mode_of(v)
}

fn mode_of(v: &str) -> Option<&'static str> {
    Some(match v.trim() {
        "n" | "native" => "native",
        "b" | "builtin" => "builtin",
        "n,b" | "native,builtin" => "native,builtin",
        "b,n" | "builtin,native" => "builtin,native",
        "" | "d" | "disabled" => "disabled",
        _ => return None,
    })
}

/// `WINEDLLOVERRIDES`' syntax: `a,b=n;c=` …
fn dll_override_list(d: &mut Draft, v: &str) -> bool {
    let mut parsed = Vec::new();
    for entry in v.split(';').map(str::trim).filter(|e| !e.is_empty()) {
        let Some((names, mode)) = entry.split_once('=') else {
            return false;
        };
        let Some(mode) = mode_of(mode) else {
            return false;
        };
        for n in names.split(',').map(|n| n.trim().to_ascii_lowercase()) {
            let n = n.strip_suffix(".dll").map(str::to_owned).unwrap_or(n);
            if !dll_name_ok(&n) || vocab::LOCKED_DLLS.contains(&n.as_str()) {
                return false;
            }
            parsed.push((n, mode));
        }
    }
    if parsed.is_empty() {
        return false;
    }
    for (n, m) in parsed {
        d.dlls.insert(n, m.to_owned());
    }
    true
}

fn dll_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// One exe file name from a `replace_command` pattern (`Launcher\.exe` → `Launcher.exe`).
fn exe_name(pattern: &str) -> Option<String> {
    let p = pattern.replace("\\.", ".");
    let name = p.rsplit(['/', '\\']).next().unwrap_or(&p).to_owned();
    let ok = name.to_ascii_lowercase().ends_with(".exe")
        && name.len() > 4
        && !p.chars().any(|c| "^$*+?()[]{}|".contains(c));
    ok.then_some(name)
}

/// Registry values that another recipe key owns (the overlay refuses them).
fn reserved_reg(key: &str, name: &str) -> bool {
    let k = key.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    let user = k.starts_with("hkcu\\") || k.starts_with("hkey_current_user\\");
    let rest = k.split_once('\\').map_or("", |(_, r)| r);
    user && matches!(
        (rest, n.as_str()),
        ("software\\wine\\mac driver", _)
            | ("control panel\\desktop", "logpixels")
            | ("software\\wine", "version")
    )
}

fn int_text(s: &str) -> Option<u64> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

/// `set_ini_options(ini_opts, cfile, encoding='utf-8', base_path=BasePath.GAME)`.
fn ini_options(d: &mut Draft, shown: &str, args: &[Expr], kwargs: &[(String, Expr)]) {
    let todo = |d: &mut Draft, why: &str| d.todos.push(format!("{shown}: {why}"));
    let (Some(opts), Some(file)) = (
        arg_str(args, kwargs, 0, "ini_opts"),
        arg_str(args, kwargs, 1, "cfile"),
    ) else {
        return todo(d, "the options or file are not literals");
    };
    let base = match arg(args, kwargs, 3, "base_path") {
        None => "game",
        Some(Expr::Path(p)) => match p.last().map(String::as_str) {
            Some("USER") => "user",
            Some("APPDATA_LOCAL") => "appdata_local",
            Some("GAME") => "game",
            _ => return todo(d, "an unknown base path"),
        },
        Some(_) => return todo(d, "a base path that is not a literal"),
    };
    let root = match base {
        "user" => "%USERPROFILE%/Documents/",
        "appdata_local" => "%USERPROFILE%/AppData/Local/",
        _ => {
            return todo(
                d,
                "edits a file in the install dir, which [[file_edit]] cannot name",
            );
        }
    };
    let file = file.replace('\\', "/");
    if file.split('/').any(|c| c == ".." || c.is_empty()) || file.starts_with('/') {
        return todo(d, "a file path outside the prefix");
    }
    let mut section = None;
    let mut rows = Vec::new();
    for line in opts
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with([';', '#']))
    {
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = Some(s.trim().to_owned());
        } else if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            if k.is_empty() {
                return todo(d, "an option without a name");
            }
            rows.push(EditRow {
                path: format!("{root}{file}"),
                section: section.clone(),
                key: k.to_owned(),
                value: v.trim().to_owned(),
            });
        } else {
            return todo(d, "an options line that is not `key=value`");
        }
    }
    if rows.is_empty() {
        return todo(d, "no options");
    }
    d.edits.extend(rows);
}

/// The title from the module docstring (`"""Game fix for Fallout 4"""`).
fn title_of(doc: Option<&str>, appid: u32) -> String {
    let t = doc.map(one_line).unwrap_or_default();
    let mut t = t.trim();
    for p in [
        "Game fix for ",
        "Game fix for: ",
        "Gamefix for ",
        "Fix for ",
        "Game fix: ",
    ] {
        if let Some(r) = t.strip_prefix(p) {
            t = r;
        }
    }
    let t = t.trim().trim_end_matches('.').trim();
    if t.is_empty() || t.eq_ignore_ascii_case("game fix") {
        format!("Steam app {appid}")
    } else {
        t.chars().take(120).collect()
    }
}

/// The text on one line, whitespace collapsed.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A kebab-case id (`Age of Empires: DE` → `age-of-empires-de`).
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
        } else if c != '\'' && c != '’' {
            dash = true;
        }
    }
    out.chars()
        .take(64)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned()
}

/// A TOML basic string.
fn q(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A TOML key: bare when it can be.
fn key(k: &str) -> String {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        k.to_owned()
    } else {
        q(k)
    }
}

fn list(items: &[String]) -> String {
    let v: Vec<String> = items.iter().map(|s| q(s)).collect();
    format!("[{}]", v.join(", "))
}

/// A fix file's appid (`gamefixes-steam/1017900.py` → 1017900); `None` for `default.py`,
/// `__init__.py` and anything else.
pub fn appid_of(file_name: &str) -> Option<u32> {
    let stem = file_name.strip_suffix(".py")?;
    let n: u32 = stem.parse().ok()?;
    (n > 0 && n.to_string() == stem).then_some(n)
}

/// The revision a re-import writes: the existing one when the body is unchanged, else one more.
pub fn next_rev(existing: Option<&str>, draft: &Draft) -> u32 {
    let Some(old) = existing else { return 1 };
    let rev = old
        .lines()
        .find_map(|l| {
            l.strip_prefix("rev = ")
                .and_then(|r| r.trim().parse::<u32>().ok())
        })
        .unwrap_or(0);
    if rev > 0 && old == draft.to_toml(rev) {
        rev
    } else {
        rev + 1
    }
}

/// Whether a recipe file's text came from this import (a re-import may replace it).
pub fn is_imported(text: &str) -> bool {
    let line = |prefix: &str| text.lines().any(|l| l.trim_start().starts_with(prefix));
    line("protonfixes = \"gamefixes-") && line("draft = true")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(text: &str) -> Outcome {
        convert(
            &Input {
                appid: 1_017_900,
                rel: "gamefixes-steam/1017900.py",
                text,
                aliases: vec![],
                commit: "28a02c25e4b895131c9ebdeda411ec3646b38151",
            },
            &BTreeSet::new(),
        )
    }

    fn draft(text: &str) -> Draft {
        match conv(text) {
            Outcome::Recipe(d) => *d,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_tokenizer_reads_strings_comments_and_blocks() {
        let toks = tokenize(
            "\"\"\"doc\nmore\"\"\"\nx = r'a\\b' 'c'  # note\ndef f(\n  a,\n):\n    pass\n",
        )
        .unwrap();
        assert!(toks.contains(&Tok::Str {
            value: "doc\nmore".into(),
            dynamic: false
        }));
        assert!(toks.contains(&Tok::Str {
            value: "a\\b".into(),
            dynamic: false
        }));
        assert!(toks.contains(&Tok::Indent) && toks.contains(&Tok::Dedent));
        assert!(
            !toks
                .iter()
                .any(|t| matches!(t, Tok::Name(n) if n == "note"))
        );
        let t = tokenize("s = 'a\\x41\\n\\q'\n").unwrap();
        assert!(t.contains(&Tok::Str {
            value: "aA\n\\q".into(),
            dynamic: false
        }));
        assert!(tokenize("s = 'open\n").is_err());
        assert!(tokenize("if x:\n        a\n    b\n").is_err());
        let f = tokenize("f'{x}'\n").unwrap();
        assert!(matches!(&f[0], Tok::Str { dynamic: true, .. }));
    }

    #[test]
    fn a_straight_line_fix_converts() {
        let d = draft(
            r#""""Game fix for Age of Empires: DE"""

from protonfixes import util
from protonfixes.logger import log


def main() -> None:
    """Changes the proton argument from the launcher to the game"""
    # Replace launcher with game exe in proton arguments
    log.info('hi')
    util.append_argument('-NoStartup')
    util.protontricks('d3dcompiler_47')
    util.protontricks('vcrun2022')
    util.protontricks('win7')
    util.set_environment('DXVK_ASYNC', '1')
    util.set_environment('PROTON_USE_WINED3D', '1')
    util.winedll_override('xactengine3_7', util.OverrideOrder.NATIVE)
    util.winedll_override('D3D9.dll', util.OverrideOrder.BUILTIN_NATIVE)
    util.replace_command('Launcher.exe', 'Game.exe')
    util.disable_esync()
    util.disable_fsync()
    util.set_cpu_topology_limit(4)
    util.regedit_add('HKCU\\Software\\Wine\\Direct3D', 'csmt', 'REG_DWORD', '0')
    util.set_ini_options('[Display]\nFullscreen=0\nVsync = 1', 'My Games/x.ini', 'utf-8', util.BasePath.USER)
"#,
        );
        assert_eq!(d.title, "Age of Empires: DE");
        assert_eq!(d.id, "age-of-empires-de");
        assert_eq!(
            d.notes.as_deref(),
            Some("Changes the proton argument from the launcher to the game")
        );
        assert_eq!(d.args, ["-NoStartup"]);
        assert_eq!(d.verbs, ["d3dcompiler_47"]);
        assert_eq!(d.windows_version.as_deref(), Some("win7"));
        assert_eq!(d.env.get("DXVK_ASYNC").map(String::as_str), Some("1"));
        assert!(!d.env.contains_key("PROTON_USE_WINED3D"));
        assert_eq!(
            d.dlls.get("xactengine3_7").map(String::as_str),
            Some("native")
        );
        assert_eq!(
            d.dlls.get("d3d9").map(String::as_str),
            Some("builtin,native")
        );
        assert_eq!(
            d.replace_exe.get("Launcher.exe").map(String::as_str),
            Some("Game.exe")
        );
        assert!(d.sync_server);
        assert_eq!(d.cpu_topology.as_deref(), Some("4:0,1,2,3"));
        assert_eq!(d.registry[0].key, "HKCU\\Software\\Wine\\Direct3D");
        assert_eq!(d.registry[0].kind, "dword");
        assert_eq!(d.edits.len(), 2);
        assert_eq!(d.edits[1].path, "%USERPROFILE%/Documents/My Games/x.ini");
        assert_eq!(d.edits[1].section.as_deref(), Some("Display"));
        assert_eq!(
            (d.edits[1].key.as_str(), d.edits[1].value.as_str()),
            ("Vsync", "1")
        );
        assert_eq!(d.todos.len(), 2, "{:?}", d.todos);
        assert!(d.todos[0].contains("vcrun2022") && d.todos[0].contains("cabextract"));
        assert!(d.todos[1].contains("PROTON_USE_WINED3D"));
        assert_eq!(d.ignored.len(), 1);
        let toml = d.to_toml(1);
        assert!(
            toml.contains("# TODO(protonfixes): util.protontricks(\"vcrun2022\")"),
            "{toml}"
        );
        assert!(toml.contains(
            "protonfixes = \"gamefixes-steam/1017900.py@28a02c25e4b895131c9ebdeda411ec3646b38151\""
        ));
        assert!(toml.contains("rating = \"untested\""));
    }

    #[test]
    fn control_flow_and_other_code_are_left_as_todo() {
        for (src, why) in [
            (
                "from protonfixes import util\nimport os\ndef main():\n    if os.path.exists('x'):\n        util.protontricks('physx')\n",
                "`if`",
            ),
            (
                "from protonfixes import util\ndef main():\n    x = 1\n",
                "assignment",
            ),
            (
                "from protonfixes import util\nimport os\ndef main():\n    os.remove('x')\n",
                "os.remove",
            ),
            (
                "from protonfixes import util\ndef helper():\n    pass\ndef main():\n    helper()\n",
                "helper",
            ),
            (
                "from protonfixes import util\nX = 1\ndef main():\n    pass\n",
                "module level",
            ),
            ("from protonfixes import util\n", "no main"),
            (
                "from protonfixes import util\ndef main():\n    util.protontricks('a') or util.protontricks('b')\n",
                "not a call",
            ),
        ] {
            match conv(src) {
                Outcome::Todo { reason, .. } => assert!(reason.contains(why), "{reason} / {why}"),
                other => panic!("{src}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_fix_with_nothing_for_macos_is_empty() {
        let o = conv(
            "from protonfixes import util\ndef main():\n    util.protontricks('corefonts')\n    util.disable_fsync()\n",
        );
        match o {
            Outcome::Empty { todos, .. } => assert_eq!(todos.len(), 1),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn dynamic_or_odd_arguments_become_todo_lines() {
        let d = draft(
            "from protonfixes import util\ndef main():\n    util.append_argument(f'-x{1}')\n    util.winedll_override('winedbg.exe', util.OverrideOrder.NATIVE)\n    util.set_environment('WINEDLLOVERRIDES', 'a,b=n;c=')\n    util.set_environment('WINEPREFIX', 'x')\n    util.regedit_add('HKCU\\\\Software\\\\Wine\\\\Mac Driver', 'RetinaMode', 'REG_SZ', 'y')\n    util.install_eac_runtime()\n",
        );
        assert_eq!(d.dlls.get("a").map(String::as_str), Some("native"));
        assert_eq!(d.dlls.get("c").map(String::as_str), Some("disabled"));
        assert_eq!(d.flags, ["anticheat-eac"]);
        assert_eq!(d.todos.len(), 5, "{:?}", d.todos);
        assert!(d.registry.is_empty());
    }

    #[test]
    fn ids_titles_and_aliases() {
        let mut taken = BTreeSet::new();
        taken.insert("postal-iii".to_owned());
        let o = convert(
            &Input {
                appid: 10_220,
                rel: "gamefixes-steam/10220.py",
                text: "\"\"\"Postal III\"\"\"\nfrom protonfixes import util\ndef main(): util.protontricks('physx')\n",
                aliases: vec![99, 5],
                commit: "c",
            },
            &taken,
        );
        let Outcome::Recipe(d) = o else {
            panic!("{o:?}")
        };
        assert_eq!(d.id, "postal-iii-10220");
        assert_eq!(d.appids, [10_220, 5, 99]);
        assert!(d.to_toml(1).contains("steam_appids = [10220, 5, 99]"));
        assert!(
            d.to_toml(1)
                .contains("protondb = \"https://www.protondb.com/app/10220\"")
        );
        assert_eq!(title_of(None, 7), "Steam app 7");
        assert_eq!(
            slug("Tom Clancy's Rainbow Six® Siege"),
            "tom-clancys-rainbow-six-siege"
        );
        assert_eq!(appid_of("1017900.py"), Some(1_017_900));
        assert_eq!(appid_of("default.py"), None);
        assert_eq!(appid_of("0123.py"), None);
    }

    #[test]
    fn a_re_import_keeps_or_bumps_the_revision() {
        let d =
            draft("from protonfixes import util\ndef main():\n    util.protontricks('physx')\n");
        assert_eq!(next_rev(None, &d), 1);
        let one = d.to_toml(1);
        assert_eq!(next_rev(Some(&one), &d), 1);
        let mut changed = d.clone();
        changed.verbs.push("openal".into());
        assert_eq!(next_rev(Some(&one), &changed), 2);
        assert!(is_imported(&one));
        assert!(!is_imported("schema = 1\n"));
    }
}

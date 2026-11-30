//! Text KeyValues: parser and writer.
//!
//! The parser accepts what Valve's files contain: quoted and unquoted tokens, `//` comments,
//! `\\` `\"` `\n` `\t` escapes, and `[$PLATFORM]` conditionals (skipped, not evaluated). The
//! writer produces the client's own layout (tabs, `"key"\t\t"value"`), the layout
//! `spikes/steam/write_acf.py` writes, so a round trip through both gives the same bytes.

use super::{Obj, Value, VdfError};

/// Parses a text VDF document into its top-level pairs.
pub fn parse_text(input: &str) -> Result<Obj, VdfError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let input = input.trim_end_matches('\0');
    let mut p = Parser {
        s: input.as_bytes(),
        src: input,
        i: 0,
    };
    let root = p.pairs(0)?;
    match p.token()? {
        None => Ok(root),
        Some(t) => Err(VdfError::at(t.start, "unexpected '}'")),
    }
}

/// Writes `root` as a text VDF document (tab-indented, `\n` line ends, final newline).
pub fn write_text(root: &Obj) -> String {
    let mut out = String::new();
    write_pairs(&mut out, root, 0);
    out
}

fn write_pairs(out: &mut String, o: &Obj, depth: usize) {
    for (k, v) in &o.0 {
        indent(out, depth);
        quote(out, k);
        match v {
            Value::Obj(child) => {
                out.push('\n');
                indent(out, depth);
                out.push_str("{\n");
                write_pairs(out, child, depth + 1);
                indent(out, depth);
                out.push_str("}\n");
            }
            scalar => {
                out.push_str("\t\t");
                quote(out, &scalar.as_str().unwrap_or_default());
                out.push('\n');
            }
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push('\t');
    }
}

fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[derive(Debug, PartialEq)]
enum Kind {
    Str(String),
    Open,
    Close,
    Cond,
}

struct Tok {
    kind: Kind,
    start: usize,
}

struct Parser<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
}

/// Nesting deeper than this is refused (a malformed or hostile file must not overflow the stack).
const MAX_DEPTH: usize = 64;

impl Parser<'_> {
    /// Pairs until EOF (depth 0) or the closing `}` (left unconsumed).
    fn pairs(&mut self, depth: usize) -> Result<Obj, VdfError> {
        if depth > MAX_DEPTH {
            return Err(VdfError::at(self.i, "nesting too deep"));
        }
        let mut obj = Obj::new();
        loop {
            let save = self.i;
            let Some(t) = self.token_skip_cond()? else {
                return Ok(obj);
            };
            let key = match t.kind {
                Kind::Str(k) => k,
                Kind::Close => {
                    self.i = save;
                    return Ok(obj);
                }
                Kind::Open => return Err(VdfError::at(t.start, "'{' where a key was expected")),
                Kind::Cond => unreachable!("skipped"),
            };
            let Some(v) = self.token_skip_cond()? else {
                return Err(VdfError::at(self.i, format!("no value for key {key:?}")));
            };
            match v.kind {
                Kind::Str(s) => obj.push(key, Value::Str(s)),
                Kind::Open => {
                    let child = self.pairs(depth + 1)?;
                    match self.token()? {
                        Some(Tok {
                            kind: Kind::Close, ..
                        }) => {}
                        _ => return Err(VdfError::at(self.i, format!("unclosed {{ of {key:?}"))),
                    }
                    obj.push(key, Value::Obj(child));
                }
                Kind::Close => {
                    return Err(VdfError::at(v.start, format!("no value for key {key:?}")));
                }
                Kind::Cond => unreachable!("skipped"),
            }
        }
    }

    fn token_skip_cond(&mut self) -> Result<Option<Tok>, VdfError> {
        loop {
            match self.token()? {
                Some(Tok {
                    kind: Kind::Cond, ..
                }) => continue,
                other => return Ok(other),
            }
        }
    }

    fn skip_ws_and_comments(&mut self) {
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c.is_ascii_whitespace() {
                self.i += 1;
            } else if c == b'/' && self.s.get(self.i + 1) == Some(&b'/') {
                while self.i < self.s.len() && self.s[self.i] != b'\n' {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
    }

    fn token(&mut self) -> Result<Option<Tok>, VdfError> {
        self.skip_ws_and_comments();
        let start = self.i;
        let Some(&c) = self.s.get(self.i) else {
            return Ok(None);
        };
        let kind = match c {
            b'{' => {
                self.i += 1;
                Kind::Open
            }
            b'}' => {
                self.i += 1;
                Kind::Close
            }
            b'"' => Kind::Str(self.quoted()?),
            b'[' => {
                let end = self.s[self.i..]
                    .iter()
                    .position(|&b| b == b']' || b == b'\n')
                    .map(|p| self.i + p);
                match end {
                    Some(e) if self.s[e] == b']' => {
                        self.i = e + 1;
                        Kind::Cond
                    }
                    _ => Kind::Str(self.unquoted()),
                }
            }
            _ => Kind::Str(self.unquoted()),
        };
        Ok(Some(Tok { kind, start }))
    }

    fn quoted(&mut self) -> Result<String, VdfError> {
        let start = self.i;
        self.i += 1; // opening quote
        let mut out = String::new();
        let mut run = self.i;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'"' => {
                    out.push_str(&self.src[run..self.i]);
                    self.i += 1;
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(&self.src[run..self.i]);
                    let next = self.s.get(self.i + 1).copied();
                    match next {
                        Some(b'\\') => out.push('\\'),
                        Some(b'"') => out.push('"'),
                        Some(b'n') => out.push('\n'),
                        Some(b't') => out.push('\t'),
                        // An unknown escape keeps both characters (Windows paths written unescaped).
                        _ => {
                            out.push('\\');
                            self.i += 1;
                            run = self.i;
                            continue;
                        }
                    }
                    self.i += 2;
                    run = self.i;
                }
                _ => self.i += 1,
            }
        }
        Err(VdfError::at(start, "unterminated string"))
    }

    fn unquoted(&mut self) -> String {
        let start = self.i;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c.is_ascii_whitespace() || c == b'"' || c == b'{' || c == b'}' {
                break;
            }
            self.i += 1;
        }
        // Token boundaries are ASCII bytes, so `start..i` is on char boundaries.
        self.src[start..self.i].to_owned()
    }
}

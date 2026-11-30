//! The stub's side of the launch spec (ARCHITECTURE §15.5, §15.6 step 1): the data types, a
//! hand-rolled parser for the TOML subset the specs use, and what a stub does with what it
//! reads.
//!
//! **This file is self-contained on purpose.** It uses `std` only and nothing else in this crate,
//! because a copy of it is archived for every shipped stub (`tests/fixtures/stubs/<ver>/reader.rs`)
//! and the compatibility harness compiles each copy against the current writer (WP-3.8). Keep it
//! that way: no `use crate::…`, no `super::…`.
//!
//! # The two files a stub reads
//!
//! - **`Resources/launch.toml`** in the bundle, written by the exporter next to the stub it
//!   copies in, so writer and reader always match. It declares `stub_reads` (the exec-spec
//!   versions this stub reads) and either a `linked` target (run `export-prepare` at each launch)
//!   or a `frozen` exec spec (standalone exports).
//! - **The emitted exec spec**, written by `wintomac-cli export-prepare --emit <path>` for a
//!   linked export at each launch. The CLI can be newer than the stub, so it emits the highest
//!   version both sides support; the stub tells it which versions it reads in [`READS_ENV`].
//!
//! # The envelope (frozen for every version)
//!
//! Every emitted file carries a root `launchspec_version = <n>`. Version `0` means "no spec":
//! the two sides share no version, and `skew` says which side is too old. Every stub, of every
//! version, understands version 0 and ignores any other key in it, so the CLI can always tell an
//! old stub "Re-export this game in wintomac".
//!
//! # Grammar (a strict subset of TOML 1.0)
//!
//! Comments (`#` to the end of the line), `[table]` and `[table.sub]` headers, and
//! `key = value` lines, where a key is bare (`A-Za-z0-9_-`) or a basic string, and a value is a
//! basic string (escapes `\" \\ \b \t \n \f \r \uXXXX \UXXXXXXXX`), a non-negative integer, a
//! boolean, or an array of those (which may span lines). Every key and every table appears at
//! most once. Within one version the schema is closed: an unknown key is an error, so any change
//! to what a version contains is a new version.

/// The exec-spec versions this stub reads (what the exporter writes into `launch.toml` as
/// `stub_reads`, and what the stub sends to `export-prepare` in [`READS_ENV`]).
pub const STUB_READS: &[u32] = &[1];

/// The emitted `launchspec_version` that carries no spec, only the reason (`skew`).
pub const NO_SPEC: u32 = 0;

/// The environment variable a stub sets for `export-prepare`: its [`STUB_READS`], comma
/// separated (`"1"`, `"1,2"`). A CLI that finds it unset assumes `1`.
pub const READS_ENV: &str = "WINTOMAC_STUB_READS";

/// The placeholder for the running bundle's path (`…/<Game>.app`) in exec-spec values.
pub const BUNDLE_VAR: &str = "${BUNDLE}";
/// The placeholder for the user's home directory in exec-spec values.
pub const HOME_VAR: &str = "${HOME}";

/// `Resources/launch.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchToml {
    /// The schema version of this file (`1`).
    pub launchspec_version: u32,
    /// The exec-spec versions the bundled stub reads.
    pub stub_reads: Vec<u32>,
    pub target: Target,
}

/// What a bundle launches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A linked export: ask `export-prepare` for a fresh spec at each launch (§15.5).
    Linked(Linked),
    /// A standalone export: the spec frozen at export time (§15.4).
    Frozen(ExecSpec),
}

/// The `[linked]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    /// `steam:588430`, `local:<uuid>`.
    pub game_id: String,
    /// `$DATA/bin/wintomac-cli` (absolute: the data root never moves, §5 rule 9).
    pub cli: String,
    /// A non-production data root, passed to the CLI as `WINTOMAC_HOME`.
    pub data_root: Option<String>,
}

/// How the stub starts the game (§15.6 step 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaunchMode {
    /// `exec()` the loader: the bundle's own process becomes the game (the default).
    Exec,
    /// Spawn the loader and wait (recipe `export.launch = "spawn"`).
    Spawn,
}

impl LaunchMode {
    pub fn key(self) -> &'static str {
        match self {
            LaunchMode::Exec => "exec",
            LaunchMode::Spawn => "spawn",
        }
    }
}

/// An exec spec: exactly what the stub starts. Values may contain [`BUNDLE_VAR`] and
/// [`HOME_VAR`], which [`ExecSpec::expanded`] replaces; nothing else is expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecSpec {
    /// The program (`${BUNDLE}/Contents/MacOS/wine`, the bundle's loader clone).
    pub exe: String,
    /// The arguments after `argv[0]` (which is `exe`).
    pub args: Vec<String>,
    pub cwd: String,
    /// The complete environment, in order (§7.3: `envp` is exactly the plan's env).
    pub env: Vec<(String, String)>,
    pub launch: LaunchMode,
    /// The runtime's `wineserver`: a stale server for this `WINEPREFIX` is killed first (§15.6
    /// step 5).
    pub wineserver: Option<String>,
    /// Where the stub writes `<ts>.log` (the last 10 runs and 50 MB are kept).
    pub log_dir: Option<String>,
}

/// What the stub does with an emitted spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StubAction {
    /// Start this spec (after [`ExecSpec::expanded`]).
    Exec(ExecSpec),
    /// The CLI no longer emits any version this stub reads: "Re-export this game in wintomac".
    ReExport { message: String },
    /// The CLI is older than this stub: "Update wintomac to play this game".
    UpdateWintomac { message: String },
    /// Anything else: "Open wintomac to repair this game" (§15.5 "Failure").
    Repair { message: String },
}

/// A file the reader refuses, with the 1-based line it stopped at (0 = the whole file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for ReadError {}

fn err<T>(line: usize, message: impl Into<String>) -> Result<T, ReadError> {
    Err(ReadError {
        line,
        message: message.into(),
    })
}

// ---------------------------------------------------------------------------------------------
// Reading the two files

/// Parses `launch.toml` (every version a shipped stub wrote: 1).
pub fn read_launch_toml(text: &str) -> Result<LaunchToml, ReadError> {
    let mut doc = Doc::parse(text)?;
    let version = doc.root_u32("launchspec_version")?;
    if version != 1 {
        return err(0, format!("launch.toml version {version} is not supported"));
    }
    let stub_reads = doc.root_u32_list("stub_reads")?;
    if stub_reads.is_empty() || stub_reads.contains(&NO_SPEC) {
        return err(0, "stub_reads must list versions from 1 up");
    }
    let kind = doc.root_str("kind")?;
    let target = match kind.as_str() {
        "linked" => {
            let mut t = doc.take_table(&["linked"])?;
            let game_id = t.req_str("game_id")?;
            let cli = t.req_str("cli")?;
            let data_root = t.opt_str("data_root")?;
            t.finish()?;
            if game_id.is_empty() {
                return err(t.line, "game_id is empty");
            }
            if !cli.starts_with('/') {
                return err(t.line, "cli must be an absolute path");
            }
            Target::Linked(Linked {
                game_id,
                cli,
                data_root,
            })
        }
        "frozen" => Target::Frozen(read_exec_v1(&mut doc)?),
        other => return err(0, format!("unknown kind {other:?} (linked or frozen)")),
    };
    doc.finish()?;
    Ok(LaunchToml {
        launchspec_version: version,
        stub_reads,
        target,
    })
}

/// Reads an emitted spec as a stub that reads `reads` does (§15.5 "Version skew").
pub fn read_emitted(text: &str, reads: &[u32]) -> Result<StubAction, ReadError> {
    let mut doc = Doc::parse(text)?;
    let version = doc.root_u32("launchspec_version")?;
    if version == NO_SPEC {
        // The envelope: lenient on purpose (a newer CLI may say more than an old stub knows).
        let skew = doc.root_str("skew").unwrap_or_default();
        let message = doc.root_str("message").unwrap_or_default();
        return Ok(match skew.as_str() {
            "stub_too_old" => StubAction::ReExport { message },
            "cli_too_old" => StubAction::UpdateWintomac { message },
            _ => StubAction::Repair { message },
        });
    }
    if !reads.contains(&version) {
        return err(
            0,
            format!("launchspec_version {version} is not one this stub reads ({reads:?})"),
        );
    }
    let spec = match version {
        1 => read_exec_v1(&mut doc)?,
        v => return err(0, format!("launchspec_version {v} has no reader")),
    };
    doc.finish()?;
    Ok(StubAction::Exec(spec))
}

/// The v1 `[exec]` and `[exec.env]` tables.
fn read_exec_v1(doc: &mut Doc) -> Result<ExecSpec, ReadError> {
    let mut t = doc.take_table(&["exec"])?;
    let exe = t.req_str("exe")?;
    let args = t.req_str_list("args")?;
    let cwd = t.req_str("cwd")?;
    let launch = match t.req_str("launch")?.as_str() {
        "exec" => LaunchMode::Exec,
        "spawn" => LaunchMode::Spawn,
        other => return err(t.line, format!("unknown launch {other:?} (exec or spawn)")),
    };
    let wineserver = t.opt_str("wineserver")?;
    let log_dir = t.opt_str("log_dir")?;
    t.finish()?;
    let mut e = doc.take_table(&["exec", "env"])?;
    let mut env = Vec::new();
    for (k, v, line) in std::mem::take(&mut e.entries) {
        match v {
            Value::Str(s) => env.push((k, s)),
            _ => return err(line, format!("env {k:?} must be a string")),
        }
    }
    Ok(ExecSpec {
        exe,
        args,
        cwd,
        env,
        launch,
        wineserver,
        log_dir,
    })
}

// ---------------------------------------------------------------------------------------------
// Expansion and validation (what the stub checks before it starts anything)

/// Replaces [`BUNDLE_VAR`] and [`HOME_VAR`] in `value`.
pub fn expand(value: &str, bundle: &str, home: &str) -> String {
    value.replace(BUNDLE_VAR, bundle).replace(HOME_VAR, home)
}

/// Directories macOS's SIP strips `DYLD_*` under (§7.3 "SIP guard").
const SIP_ROOTS: [&str; 4] = ["/bin/", "/sbin/", "/usr/", "/System/"];

impl ExecSpec {
    /// The spec with every placeholder replaced, checked as the stub checks it before `exec`.
    pub fn expanded(&self, bundle: &str, home: &str) -> Result<ExecSpec, ReadError> {
        let x = |s: &str| expand(s, bundle, home);
        let spec = ExecSpec {
            exe: x(&self.exe),
            args: self.args.iter().map(|a| x(a)).collect(),
            cwd: x(&self.cwd),
            env: self.env.iter().map(|(k, v)| (k.clone(), x(v))).collect(),
            launch: self.launch,
            wineserver: self.wineserver.as_deref().map(x),
            log_dir: self.log_dir.as_deref().map(x),
        };
        spec.validate()?;
        Ok(spec)
    }

    /// The checks [`ExecSpec::expanded`] runs: absolute paths, no NUL, well-formed env keys, and
    /// no `DYLD_*` variable for a program under a SIP-protected root.
    pub fn validate(&self) -> Result<(), ReadError> {
        let abs = |what: &str, p: &str| {
            if p.starts_with('/') {
                Ok(())
            } else {
                err(0, format!("{what} must be an absolute path: {p:?}"))
            }
        };
        abs("exe", &self.exe)?;
        abs("cwd", &self.cwd)?;
        if let Some(w) = &self.wineserver {
            abs("wineserver", w)?;
        }
        if let Some(l) = &self.log_dir {
            abs("log_dir", l)?;
        }
        let all = std::iter::once(&self.exe)
            .chain(&self.args)
            .chain(std::iter::once(&self.cwd))
            .chain(self.env.iter().flat_map(|(k, v)| [k, v]))
            .chain(self.wineserver.iter())
            .chain(self.log_dir.iter());
        for s in all {
            if s.contains('\0') {
                return err(0, "a value contains a NUL byte");
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for (k, _) in &self.env {
            if k.is_empty() || k.contains('=') {
                return err(0, format!("bad environment key {k:?}"));
            }
            if !seen.insert(k.as_str()) {
                return err(0, format!("environment key {k:?} appears twice"));
            }
        }
        let protected = SIP_ROOTS.iter().any(|r| self.exe.starts_with(r))
            && !self.exe.starts_with("/usr/local/");
        if protected && self.env.iter().any(|(k, _)| k.starts_with("DYLD_")) {
            return err(
                0,
                format!(
                    "{} is under a SIP-protected root, which strips DYLD_* variables",
                    self.exe
                ),
            );
        }
        Ok(())
    }
}

/// `reads` as the value of [`READS_ENV`] (`"1,2"`).
pub fn reads_env_value(reads: &[u32]) -> String {
    let parts: Vec<String> = reads.iter().map(u32::to_string).collect();
    parts.join(",")
}

/// What a stub that reads `reads` would do with `text`, as flat `key=value` pairs, with the
/// placeholders expanded for `bundle` and `home`. The compatibility harness compares this, for
/// every archived stub, with what the current writer meant (WP-3.8).
///
/// Keys: `action` (`exec`, `reexport`, `update`, `repair` or `error`); for `exec`: `exe`,
/// `arg[i]`, `cwd`, `env.<KEY>` (in order), `launch`, then `wineserver` and `log_dir` when set;
/// otherwise `message`.
pub fn probe(text: &str, reads: &[u32], bundle: &str, home: &str) -> Vec<(String, String)> {
    let kv = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    match read_emitted(text, reads) {
        Ok(StubAction::Exec(spec)) => match spec.expanded(bundle, home) {
            Ok(s) => {
                let mut out = vec![kv("action", "exec"), kv("exe", &s.exe)];
                for (i, a) in s.args.iter().enumerate() {
                    out.push((format!("arg[{i}]"), a.clone()));
                }
                out.push(kv("cwd", &s.cwd));
                for (k, v) in &s.env {
                    out.push((format!("env.{k}"), v.clone()));
                }
                out.push(kv("launch", s.launch.key()));
                if let Some(w) = &s.wineserver {
                    out.push(kv("wineserver", w));
                }
                if let Some(l) = &s.log_dir {
                    out.push(kv("log_dir", l));
                }
                out
            }
            Err(e) => vec![kv("action", "error"), kv("message", &e.to_string())],
        },
        Ok(StubAction::ReExport { message }) => {
            vec![kv("action", "reexport"), kv("message", &message)]
        }
        Ok(StubAction::UpdateWintomac { message }) => {
            vec![kv("action", "update"), kv("message", &message)]
        }
        Ok(StubAction::Repair { message }) => vec![kv("action", "repair"), kv("message", &message)],
        Err(e) => vec![kv("action", "error"), kv("message", &e.to_string())],
    }
}

// ---------------------------------------------------------------------------------------------
// The TOML subset

/// A parsed value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Str(String),
    Int(u64),
    Bool(bool),
    Array(Vec<Value>),
}

impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Value::Str(_) => "a string",
            Value::Int(_) => "an integer",
            Value::Bool(_) => "a boolean",
            Value::Array(_) => "an array",
        }
    }
}

/// One table: its header path (`[]` for the root), the line of its header, and its entries in
/// file order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Table {
    path: Vec<String>,
    line: usize,
    entries: Vec<(String, Value, usize)>,
}

impl Table {
    fn take(&mut self, key: &str) -> Option<(Value, usize)> {
        let i = self.entries.iter().position(|(k, _, _)| k == key)?;
        let (_, v, line) = self.entries.remove(i);
        Some((v, line))
    }

    fn req(&mut self, key: &str) -> Result<(Value, usize), ReadError> {
        match self.take(key) {
            Some(v) => Ok(v),
            None => err(self.line, format!("missing key {}", self.name(key))),
        }
    }

    fn name(&self, key: &str) -> String {
        if self.path.is_empty() {
            key.to_owned()
        } else {
            format!("{}.{key}", self.path.join("."))
        }
    }

    fn want_str(&self, key: &str, v: Value, line: usize) -> Result<String, ReadError> {
        match v {
            Value::Str(s) => Ok(s),
            other => err(
                line,
                format!("{} must be a string, not {}", self.name(key), other.kind()),
            ),
        }
    }

    fn req_str(&mut self, key: &str) -> Result<String, ReadError> {
        let (v, line) = self.req(key)?;
        self.want_str(key, v, line)
    }

    fn opt_str(&mut self, key: &str) -> Result<Option<String>, ReadError> {
        match self.take(key) {
            Some((v, line)) => self.want_str(key, v, line).map(Some),
            None => Ok(None),
        }
    }

    fn req_u32(&mut self, key: &str) -> Result<u32, ReadError> {
        let (v, line) = self.req(key)?;
        match v {
            Value::Int(n) => {
                u32::try_from(n).or_else(|_| err(line, format!("{} is too large", self.name(key))))
            }
            other => err(
                line,
                format!(
                    "{} must be an integer, not {}",
                    self.name(key),
                    other.kind()
                ),
            ),
        }
    }

    fn req_list(&mut self, key: &str) -> Result<(Vec<Value>, usize), ReadError> {
        let (v, line) = self.req(key)?;
        match v {
            Value::Array(a) => Ok((a, line)),
            other => err(
                line,
                format!("{} must be an array, not {}", self.name(key), other.kind()),
            ),
        }
    }

    fn req_str_list(&mut self, key: &str) -> Result<Vec<String>, ReadError> {
        let (items, line) = self.req_list(key)?;
        items
            .into_iter()
            .map(|v| match v {
                Value::Str(s) => Ok(s),
                other => err(
                    line,
                    format!("{} holds {}, not strings", self.name(key), other.kind()),
                ),
            })
            .collect()
    }

    fn req_u32_list(&mut self, key: &str) -> Result<Vec<u32>, ReadError> {
        let (items, line) = self.req_list(key)?;
        items
            .into_iter()
            .map(|v| match v {
                Value::Int(n) => u32::try_from(n).or_else(|_| {
                    err(
                        line,
                        format!("{} holds a value that is too large", self.name(key)),
                    )
                }),
                other => err(
                    line,
                    format!("{} holds {}, not integers", self.name(key), other.kind()),
                ),
            })
            .collect()
    }

    /// Refuses whatever the schema did not take.
    fn finish(&self) -> Result<(), ReadError> {
        match self.entries.first() {
            Some((k, _, line)) => err(*line, format!("unknown key {}", self.name(k))),
            None => Ok(()),
        }
    }
}

/// A parsed document: the root table first, then every `[table]` in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Doc {
    tables: Vec<Table>,
}

impl Doc {
    fn parse(text: &str) -> Result<Doc, ReadError> {
        Parser::new(text).document()
    }

    fn root(&mut self) -> &mut Table {
        // The parser always creates the root table first.
        &mut self.tables[0]
    }

    fn root_u32(&mut self, key: &str) -> Result<u32, ReadError> {
        self.root().req_u32(key)
    }

    fn root_u32_list(&mut self, key: &str) -> Result<Vec<u32>, ReadError> {
        self.root().req_u32_list(key)
    }

    fn root_str(&mut self, key: &str) -> Result<String, ReadError> {
        self.root().req_str(key)
    }

    /// Removes the table at `path` (an empty one when it is absent).
    fn take_table(&mut self, path: &[&str]) -> Result<Table, ReadError> {
        match self.tables.iter().position(|t| t.path == path) {
            Some(i) if i > 0 => Ok(self.tables.remove(i)),
            _ => Ok(Table {
                path: path.iter().map(|s| (*s).to_owned()).collect(),
                line: 0,
                entries: Vec::new(),
            }),
        }
    }

    /// Refuses any key or table the schema did not take.
    fn finish(&self) -> Result<(), ReadError> {
        for t in &self.tables {
            if !t.path.is_empty() {
                return err(t.line, format!("unknown table [{}]", t.path.join(".")));
            }
            t.finish()?;
        }
        Ok(())
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

impl Parser {
    fn new(text: &str) -> Parser {
        Parser {
            chars: text.chars().collect(),
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    /// Spaces and tabs.
    fn blank(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.bump();
        }
    }

    /// A comment up to (not including) the newline.
    fn comment(&mut self) {
        if self.peek() == Some('#') {
            while let Some(c) = self.peek() {
                if c == '\n' {
                    break;
                }
                if c != '\t' && (c < ' ' || c == '\u{7f}') && c != '\r' {
                    // Control characters are not allowed in comments either.
                    break;
                }
                self.bump();
            }
        }
    }

    /// The end of a line: optional blanks and comment, then `\n`, `\r\n` or the end.
    fn end_of_line(&mut self) -> Result<(), ReadError> {
        self.blank();
        self.comment();
        match self.peek() {
            None => Ok(()),
            Some('\n') => {
                self.bump();
                Ok(())
            }
            Some('\r') if self.chars.get(self.pos + 1) == Some(&'\n') => {
                self.bump();
                self.bump();
                Ok(())
            }
            Some(c) => err(self.line, format!("unexpected {c:?} at the end of a line")),
        }
    }

    /// Blanks, comments and newlines (inside arrays).
    fn space(&mut self) -> Result<(), ReadError> {
        loop {
            self.blank();
            self.comment();
            match self.peek() {
                Some('\n') => {
                    self.bump();
                }
                Some('\r') if self.chars.get(self.pos + 1) == Some(&'\n') => {
                    self.bump();
                    self.bump();
                }
                _ => return Ok(()),
            }
        }
    }

    fn document(mut self) -> Result<Doc, ReadError> {
        let mut tables = vec![Table {
            path: Vec::new(),
            line: 0,
            entries: Vec::new(),
        }];
        loop {
            self.blank();
            match self.peek() {
                None => break,
                Some('#' | '\n' | '\r') => self.end_of_line()?,
                Some('[') => {
                    let line = self.line;
                    self.bump();
                    self.blank();
                    let mut path = vec![self.key()?];
                    loop {
                        self.blank();
                        match self.bump() {
                            Some('.') => {
                                self.blank();
                                path.push(self.key()?);
                            }
                            Some(']') => break,
                            _ => return err(line, "malformed table header"),
                        }
                    }
                    if tables.iter().any(|t| t.path == path) {
                        return err(line, format!("table [{}] appears twice", path.join(".")));
                    }
                    self.end_of_line()?;
                    tables.push(Table {
                        path,
                        line,
                        entries: Vec::new(),
                    });
                }
                Some(_) => {
                    let line = self.line;
                    let key = self.key()?;
                    self.blank();
                    if self.bump() != Some('=') {
                        return err(line, format!("expected '=' after {key:?}"));
                    }
                    self.blank();
                    let value = self.value()?;
                    self.end_of_line()?;
                    let table = tables.last_mut().map(|t| &mut t.entries);
                    let Some(entries) = table else {
                        return err(line, "no table");
                    };
                    if entries.iter().any(|(k, _, _)| *k == key) {
                        return err(line, format!("key {key:?} appears twice"));
                    }
                    entries.push((key, value, line));
                }
            }
        }
        Ok(Doc { tables })
    }

    fn key(&mut self) -> Result<String, ReadError> {
        if self.peek() == Some('"') {
            return self.string();
        }
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            self.bump();
        }
        if self.pos == start {
            return err(self.line, "expected a key");
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn value(&mut self) -> Result<Value, ReadError> {
        match self.peek() {
            Some('"') => self.string().map(Value::Str),
            Some('[') => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    self.space()?;
                    if self.peek() == Some(']') {
                        self.bump();
                        break;
                    }
                    items.push(self.value()?);
                    self.space()?;
                    match self.bump() {
                        Some(',') => {}
                        Some(']') => break,
                        _ => return err(self.line, "expected ',' or ']' in an array"),
                    }
                }
                Ok(Value::Array(items))
            }
            Some('t' | 'f') => {
                let word = self.word();
                match word.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    _ => err(self.line, format!("unknown value {word:?}")),
                }
            }
            Some(c) if c.is_ascii_digit() => {
                let word = self.word();
                if word.len() > 1 && word.starts_with('0') {
                    return err(self.line, format!("leading zero in {word:?}"));
                }
                word.parse::<u64>()
                    .map(Value::Int)
                    .or_else(|_| err(self.line, format!("not an integer: {word:?}")))
            }
            _ => err(self.line, "expected a value"),
        }
    }

    /// Letters, digits and `_+-.:` (enough to reject what this subset does not support).
    fn word(&mut self) -> String {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || "_+-.:".contains(c)) {
            self.bump();
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn string(&mut self) -> Result<String, ReadError> {
        let line = self.line;
        self.bump(); // the opening quote
        if self.peek() == Some('"') && self.chars.get(self.pos + 1) == Some(&'"') {
            return err(line, "multi-line strings are not supported");
        }
        let mut out = String::new();
        loop {
            match self.bump() {
                None | Some('\n') => return err(line, "unterminated string"),
                Some('"') => return Ok(out),
                Some('\\') => match self.bump() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('b') => out.push('\u{8}'),
                    Some('t') => out.push('\t'),
                    Some('n') => out.push('\n'),
                    Some('f') => out.push('\u{c}'),
                    Some('r') => out.push('\r'),
                    Some('u') => out.push(self.unicode(4, line)?),
                    Some('U') => out.push(self.unicode(8, line)?),
                    other => {
                        return err(line, format!("unknown escape \\{}", other.unwrap_or(' ')));
                    }
                },
                Some(c) if c != '\t' && (c < ' ' || c == '\u{7f}') => {
                    return err(
                        line,
                        format!("control character {:#x} in a string", c as u32),
                    );
                }
                Some(c) => out.push(c),
            }
        }
    }

    fn unicode(&mut self, digits: usize, line: usize) -> Result<char, ReadError> {
        let mut n = 0u32;
        for _ in 0..digits {
            let d = self.bump().and_then(|c| c.to_digit(16)).ok_or(ReadError {
                line,
                message: "malformed unicode escape".into(),
            })?;
            n = n * 16 + d;
        }
        char::from_u32(n).ok_or(ReadError {
            line,
            message: format!("\\u{n:x} is not a Unicode scalar value"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINKED: &str = r#"# wintomac launch spec
launchspec_version = 1
stub_reads = [1]
kind = "linked"

[linked]
game_id = "steam:588430"
cli = "/Users/u/Library/Application Support/wintomac/bin/wintomac-cli"
"#;

    const EMITTED: &str = r#"launchspec_version = 1

[exec]
exe = "${BUNDLE}/Contents/MacOS/wine"
args = ["C:\\Program Files\\Game\\game.exe", "-windowed"]
cwd = "${HOME}/Games"
launch = "exec"
wineserver = "/rt/bin/wineserver"

[exec.env]
"WINEPREFIX" = "${HOME}/pfx"
"WINEDEBUG" = "-all"
"#;

    #[test]
    fn reads_a_linked_launch_toml() {
        let l = read_launch_toml(LINKED).unwrap();
        assert_eq!(l.stub_reads, vec![1]);
        assert_eq!(
            l.target,
            Target::Linked(Linked {
                game_id: "steam:588430".into(),
                cli: "/Users/u/Library/Application Support/wintomac/bin/wintomac-cli".into(),
                data_root: None,
            })
        );
    }

    #[test]
    fn reads_an_emitted_spec_and_expands_it() {
        let StubAction::Exec(spec) = read_emitted(EMITTED, &[1]).unwrap() else {
            panic!("not an exec");
        };
        assert_eq!(spec.args[0], r"C:\Program Files\Game\game.exe");
        let s = spec.expanded("/Applications/Game.app", "/Users/u").unwrap();
        assert_eq!(s.exe, "/Applications/Game.app/Contents/MacOS/wine");
        assert_eq!(s.cwd, "/Users/u/Games");
        assert_eq!(
            s.env,
            vec![
                ("WINEPREFIX".to_owned(), "/Users/u/pfx".to_owned()),
                ("WINEDEBUG".to_owned(), "-all".to_owned())
            ]
        );
    }

    #[test]
    fn the_no_spec_envelope_names_the_side_that_is_too_old() {
        let old =
            "launchspec_version = 0\nskew = \"stub_too_old\"\nmessage = \"m\"\nfuture = [1, 2]\n";
        assert_eq!(
            read_emitted(old, &[1]).unwrap(),
            StubAction::ReExport {
                message: "m".into()
            }
        );
        let new = "launchspec_version = 0\nskew = \"cli_too_old\"\n";
        assert!(matches!(
            read_emitted(new, &[1]).unwrap(),
            StubAction::UpdateWintomac { .. }
        ));
        let odd = "launchspec_version = 0\nskew = \"tuesday\"\n";
        assert!(matches!(
            read_emitted(odd, &[1]).unwrap(),
            StubAction::Repair { .. }
        ));
    }

    #[test]
    fn refuses_what_the_schema_does_not_know() {
        let cases: Vec<(String, &str)> = vec![
            ("launchspec_version = 2\n".into(), "not one this stub reads"),
            (format!("{EMITTED}\n[extra]\n"), "unknown table [extra]"),
            (
                EMITTED.replace("launch = \"exec\"", "launch = \"exec\"\nnice = 5"),
                "unknown key exec.nice",
            ),
            (EMITTED.replace("cwd = ", "cwd2 = "), "missing key exec.cwd"),
            (
                "launchspec_version = 1\nlaunchspec_version = 1\n".into(),
                "appears twice",
            ),
            ("launchspec_version = 01\n".into(), "leading zero"),
            ("launchspec_version = \"1\"\n".into(), "must be an integer"),
            ("a.b = 1\n".into(), "expected '='"),
        ];
        for (text, needle) in cases {
            let e = read_emitted(&text, &[1]).unwrap_err();
            assert!(e.to_string().contains(needle), "{text:?}: {e}");
        }
    }

    #[test]
    fn validation_refuses_relative_paths_bad_env_and_dyld_under_sip() {
        let base = ExecSpec {
            exe: "/a/wine".into(),
            args: vec![],
            cwd: "/".into(),
            env: vec![("A".into(), "1".into())],
            launch: LaunchMode::Exec,
            wineserver: None,
            log_dir: None,
        };
        assert!(base.validate().is_ok());
        let mut s = base.clone();
        s.exe = "wine".into();
        assert!(s.validate().is_err());
        let mut s = base.clone();
        s.env.push(("A".into(), "2".into()));
        assert!(s.validate().is_err());
        let mut s = base.clone();
        s.env.push(("B=C".into(), "2".into()));
        assert!(s.validate().is_err());
        let mut s = base.clone();
        s.exe = "/usr/bin/env".into();
        s.env
            .push(("DYLD_FALLBACK_LIBRARY_PATH".into(), "/x".into()));
        assert!(s.validate().unwrap_err().to_string().contains("SIP"));
        s.exe = "/usr/local/bin/wine".into();
        assert!(s.validate().is_ok());
    }

    #[test]
    fn strings_unescape_and_arrays_span_lines() {
        let text = "launchspec_version = 0\nskew = \"a\\\"b\\\\c\\u00e9\\U0001F600\\t\"\nx = [\n  1, # one\n  2,\n]\n";
        let mut d = Doc::parse(text).unwrap();
        assert_eq!(d.root_str("skew").unwrap(), "a\"b\\c\u{e9}\u{1F600}\t");
        assert_eq!(d.root_u32_list("x").unwrap(), vec![1, 2]);
        assert!(Doc::parse("s = \"unterminated\n").is_err());
        assert!(Doc::parse("s = \"\\q\"\n").is_err());
        assert!(Doc::parse("s = \"\"\"multi\"\"\"\n").is_err());
        assert!(Doc::parse("s = \"\\uD800\"\n").is_err());
    }

    #[test]
    fn probe_flattens_what_the_stub_would_do() {
        let p = probe(EMITTED, &[1], "/B.app", "/H");
        let get = |k: &str| p.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str());
        assert_eq!(get("action"), Some("exec"));
        assert_eq!(get("exe"), Some("/B.app/Contents/MacOS/wine"));
        assert_eq!(get("arg[1]"), Some("-windowed"));
        assert_eq!(get("env.WINEPREFIX"), Some("/H/pfx"));
        assert_eq!(get("log_dir"), None);
        let p = probe("garbage", &[1], "/B.app", "/H");
        assert_eq!(p[0], ("action".into(), "error".into()));
    }

    #[test]
    fn reads_env_value_joins_with_commas() {
        assert_eq!(reads_env_value(&[1]), "1");
        assert_eq!(reads_env_value(&[1, 2, 5]), "1,2,5");
    }
}

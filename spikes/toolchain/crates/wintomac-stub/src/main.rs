//! wintomac-stub (toolchain spike): the tiny `Contents/MacOS/<Game>` launcher for exported .apps.
//!
//! Reads `../Resources/launch.toml` relative to its own executable (or `$WINTOMAC_STUB_SPEC`),
//! sets the environment and `exec`s the program, so the game process replaces the stub and keeps
//! the bundle's identity. No tokio, no reqwest. The default build uses a hand-rolled parser for a
//! small TOML subset; `--features toml-spec` swaps in serde + toml to measure what that costs.
//!
//! Spec format:
//! ```toml
//! program = "/path/to/wine"
//! args = ["C:\\game\\game.exe", "-windowed"]
//! cwd = "/path/to/prefix/drive_c/game"   # optional
//! [env]
//! WINEPREFIX = "/path/to/prefix"
//! ```
//!
//! Every string may use `${BUNDLE}` (the enclosing `.app` directory) and `${HOME}`, so one spec
//! format covers both export modes: standalone (`${BUNDLE}/Contents/Resources/runtime/...`) and
//! linked (wintomac's shared runtime under `${HOME}/Library/Application Support/wintomac`).

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

#[derive(Debug, Default, PartialEq)]
#[cfg_attr(feature = "toml-spec", derive(serde::Deserialize))]
struct Spec {
    program: String,
    #[cfg_attr(feature = "toml-spec", serde(default))]
    args: Vec<String>,
    cwd: Option<String>,
    #[cfg_attr(feature = "toml-spec", serde(default))]
    env: Vec<(String, String)>,
}

#[cfg(feature = "toml-spec")]
fn parse(text: &str) -> Result<Spec, String> {
    #[derive(serde::Deserialize)]
    struct Raw {
        program: String,
        #[serde(default)]
        args: Vec<String>,
        cwd: Option<String>,
        #[serde(default)]
        env: std::collections::BTreeMap<String, String>,
    }
    let r: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
    Ok(Spec { program: r.program, args: r.args, cwd: r.cwd, env: r.env.into_iter().collect() })
}

#[cfg(not(feature = "toml-spec"))]
fn parse(text: &str) -> Result<Spec, String> {
    let mut spec = Spec::default();
    let mut in_env = false;
    for (n, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_env = match line {
                "[env]" => true,
                _ => return Err(format!("line {}: unknown table {line}", n + 1)),
            };
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(|| format!("line {}: expected key = value", n + 1))?;
        let (key, value) = (key.trim(), value.trim());
        let err = |e: String| format!("line {}: {e}", n + 1);
        if in_env {
            spec.env.push((key.to_string(), parse_str(value).map_err(err)?));
            continue;
        }
        match key {
            "program" => spec.program = parse_str(value).map_err(err)?,
            "cwd" => spec.cwd = Some(parse_str(value).map_err(err)?),
            "args" => spec.args = parse_array(value).map_err(err)?,
            _ => return Err(format!("line {}: unknown key {key}", n + 1)),
        }
    }
    if spec.program.is_empty() {
        return Err("missing `program`".into());
    }
    Ok(spec)
}

#[cfg(not(feature = "toml-spec"))]
fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in line.char_indices() {
        match c {
            _ if esc => esc = false,
            '\\' if in_str => esc = true,
            '"' => in_str = !in_str,
            '#' if !in_str => return &line[..i],
            _ => {}
        }
    }
    line
}

/// Basic TOML string: "..." with \\ \" \n \t escapes.
#[cfg(not(feature = "toml-spec"))]
fn parse_str(v: &str) -> Result<String, String> {
    let (s, rest) = take_str(v)?;
    if !rest.trim().is_empty() {
        return Err(format!("trailing characters after string: {rest}"));
    }
    Ok(s)
}

#[cfg(not(feature = "toml-spec"))]
fn take_str(v: &str) -> Result<(String, &str), String> {
    let v = v.trim_start();
    let body = v.strip_prefix('"').ok_or("expected a \"string\"")?;
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Ok((out, &body[i + 1..])),
            '\\' => match chars.next().map(|(_, c)| c) {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                other => return Err(format!("unsupported escape \\{other:?}")),
            },
            c => out.push(c),
        }
    }
    Err("unterminated string".into())
}

#[cfg(not(feature = "toml-spec"))]
fn parse_array(v: &str) -> Result<Vec<String>, String> {
    let mut rest = v.trim().strip_prefix('[').ok_or("expected [")?.trim_start();
    let mut out = Vec::new();
    loop {
        if let Some(r) = rest.strip_prefix(']') {
            return if r.trim().is_empty() { Ok(out) } else { Err("trailing characters after ]".into()) };
        }
        let (s, r) = take_str(rest)?;
        out.push(s);
        rest = r.trim_start();
        rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    }
}

/// Expand `${BUNDLE}` and `${HOME}` in every string of the spec.
fn expand(spec: &mut Spec, bundle: &str, home: &str) {
    let x = |s: &mut String| {
        if s.contains("${") {
            *s = s.replace("${BUNDLE}", bundle).replace("${HOME}", home);
        }
    };
    x(&mut spec.program);
    spec.args.iter_mut().for_each(x);
    if let Some(c) = spec.cwd.as_mut() {
        x(c);
    }
    spec.env.iter_mut().for_each(|(_, v)| x(v));
}

/// `<App>.app` for an exe at `<App>.app/Contents/MacOS/<stub>`.
fn bundle_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    exe.ancestors().nth(3).map(Path::to_path_buf).ok_or_else(|| "stub is not inside Contents/MacOS".into())
}

fn spec_path() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("WINTOMAC_STUB_SPEC") {
        return Ok(PathBuf::from(p));
    }
    Ok(bundle_dir()?.join("Contents/Resources/launch.toml"))
}

fn main() -> ExitCode {
    let result = (|| -> Result<std::convert::Infallible, String> {
        let path = spec_path()?;
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut spec = parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let home = std::env::var("HOME").unwrap_or_default();
        expand(&mut spec, &bundle_dir()?.to_string_lossy(), &home);
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args).envs(spec.env.iter().map(|(k, v)| (k, v)));
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        // Forward extra CLI args (e.g. from `open --args`).
        cmd.args(std::env::args_os().skip(1));
        Err(format!("exec {}: {}", spec.program, cmd.exec()))
    })();
    match result {
        Ok(never) => match never {},
        Err(e) => {
            eprintln!("wintomac-stub: {e}");
            ExitCode::from(127)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"
# exported by wintomac
program = "/opt/wine/bin/wine"   # comment after value
args = ["C:\\Games\\Foo\\foo.exe", "-windowed", "a # not a comment"]
cwd = "/tmp"

[env]
WINEPREFIX = "/Users/x/Library/Application Support/wintomac/exports/foo/prefix"
WINEDLLOVERRIDES = "winemenubuilder.exe=d"
"#;

    #[test]
    fn parses_spec() {
        let s = parse(SPEC).unwrap();
        assert_eq!(s.program, "/opt/wine/bin/wine");
        assert_eq!(s.args, vec!["C:\\Games\\Foo\\foo.exe", "-windowed", "a # not a comment"]);
        assert_eq!(s.cwd.as_deref(), Some("/tmp"));
        assert_eq!(s.env.len(), 2);
        assert!(s.env.contains(&("WINEDLLOVERRIDES".into(), "winemenubuilder.exe=d".into())));
    }

    #[test]
    fn expands_bundle_and_home() {
        let mut s = parse(
            "program = \"${BUNDLE}/Contents/Resources/runtime/bin/wine\"\n[env]\nWINEPREFIX = \"${HOME}/p\"\n",
        )
        .unwrap();
        expand(&mut s, "/Applications/Foo.app", "/Users/u");
        assert_eq!(s.program, "/Applications/Foo.app/Contents/Resources/runtime/bin/wine");
        assert_eq!(s.env, vec![("WINEPREFIX".to_string(), "/Users/u/p".to_string())]);
    }

    #[test]
    fn rejects_missing_program() {
        assert!(parse("args = []\n").is_err());
    }
}

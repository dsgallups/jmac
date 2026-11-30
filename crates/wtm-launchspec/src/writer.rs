//! The writing side: `launch.toml` for the exporter (WP-5.1) and the emitted exec spec for
//! `export-prepare` (WP-5.5). Every rendered file is valid TOML 1.0 inside the subset that
//! [`crate::reader`] parses (the property tests check both with the `toml` crate).

use crate::reader::{ExecSpec, LaunchToml, NO_SPEC, Target};
use crate::{Skew, cli_emits, negotiate};
use std::fmt::Write as _;

/// The schema version of the `launch.toml` the current exporter writes.
pub const LAUNCH_TOML_VERSION: u32 = 1;

/// A TOML basic string (`"…"`), escaping what TOML requires.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c < ' ' || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn int_list(v: &[u32]) -> String {
    let parts: Vec<String> = v.iter().map(u32::to_string).collect();
    format!("[{}]", parts.join(", "))
}

fn str_list(v: &[String]) -> String {
    let parts: Vec<String> = v.iter().map(|s| quote(s)).collect();
    format!("[{}]", parts.join(", "))
}

/// `Resources/launch.toml` for a bundle whose stub reads `l.stub_reads`.
pub fn render_launch_toml(l: &LaunchToml) -> String {
    let mut out = String::from(
        "# wintomac launch spec (wtm-launchspec): written by the exporter, read by wintomac-stub.\n",
    );
    let _ = writeln!(out, "launchspec_version = {}", l.launchspec_version);
    let _ = writeln!(out, "stub_reads = {}", int_list(&l.stub_reads));
    match &l.target {
        Target::Linked(k) => {
            out.push_str("kind = \"linked\"\n\n[linked]\n");
            let _ = writeln!(out, "game_id = {}", quote(&k.game_id));
            let _ = writeln!(out, "cli = {}", quote(&k.cli));
            if let Some(d) = &k.data_root {
                let _ = writeln!(out, "data_root = {}", quote(d));
            }
        }
        Target::Frozen(spec) => {
            out.push_str("kind = \"frozen\"\n\n");
            exec_v1(&mut out, spec);
        }
    }
    out
}

/// The v1 `[exec]` and `[exec.env]` tables.
fn exec_v1(out: &mut String, spec: &ExecSpec) {
    out.push_str("[exec]\n");
    let _ = writeln!(out, "exe = {}", quote(&spec.exe));
    let _ = writeln!(out, "args = {}", str_list(&spec.args));
    let _ = writeln!(out, "cwd = {}", quote(&spec.cwd));
    let _ = writeln!(out, "launch = {}", quote(spec.launch.key()));
    if let Some(w) = &spec.wineserver {
        let _ = writeln!(out, "wineserver = {}", quote(w));
    }
    if let Some(l) = &spec.log_dir {
        let _ = writeln!(out, "log_dir = {}", quote(l));
    }
    out.push_str("\n[exec.env]\n");
    for (k, v) in &spec.env {
        let _ = writeln!(out, "{} = {}", quote(k), quote(v));
    }
}

/// A spec that the requested version cannot express.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrepresentable {
    pub version: u32,
    pub why: String,
}

impl std::fmt::Display for Unrepresentable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "launchspec_version {}: {}", self.version, self.why)
    }
}

impl std::error::Error for Unrepresentable {}

/// `spec` as an emitted file of `version` (every version the CLI still emits: [`cli_emits`]).
pub fn render_exec(spec: &ExecSpec, version: u32) -> Result<String, Unrepresentable> {
    match version {
        1 => {
            let mut out = String::from("launchspec_version = 1\n\n");
            exec_v1(&mut out, spec);
            Ok(out)
        }
        v => Err(Unrepresentable {
            version: v,
            why: format!("the CLI emits {:?}", cli_emits()),
        }),
    }
}

/// The version-0 file: no spec, only which side is too old (the frozen envelope, see
/// [`crate::reader`]). `stub_reads` is echoed for the logs.
pub fn render_no_spec(skew: Skew, stub_reads: &[u32]) -> String {
    let emits = cli_emits();
    let mut out = String::new();
    let _ = writeln!(out, "launchspec_version = {NO_SPEC}");
    let _ = writeln!(out, "skew = {}", quote(skew.key()));
    let _ = writeln!(out, "message = {}", quote(skew.message()));
    let _ = writeln!(out, "stub_reads = {}", int_list(stub_reads));
    let _ = writeln!(
        out,
        "cli_emits = {}",
        int_list(&emits.collect::<Vec<u32>>())
    );
    out
}

/// What `export-prepare --emit` writes for a stub that reads `stub_reads`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emitted {
    /// The `launchspec_version` written (0 when there is no common version).
    pub version: u32,
    pub skew: Option<Skew>,
    pub text: String,
}

/// Negotiates the version with the stub (§15.5: the highest one both sides support) and renders
/// `spec` at it, or the version-0 file when they share none.
pub fn emit(spec: &ExecSpec, stub_reads: &[u32]) -> Emitted {
    let no_spec = |skew: Skew| Emitted {
        version: NO_SPEC,
        skew: Some(skew),
        text: render_no_spec(skew, stub_reads),
    };
    match negotiate(stub_reads, cli_emits()) {
        Ok(v) => match render_exec(spec, v) {
            Ok(text) => Emitted {
                version: v,
                skew: None,
                text,
            },
            Err(_) => no_spec(Skew::StubTooOld),
        },
        Err(skew) => no_spec(skew),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{LaunchMode, Linked, StubAction, read_emitted, read_launch_toml};

    fn spec() -> ExecSpec {
        ExecSpec {
            exe: "${BUNDLE}/Contents/MacOS/wine".into(),
            args: vec![r"C:\Games\x.exe".into(), "say \"hi\"\n".into()],
            cwd: "${HOME}".into(),
            env: vec![
                ("WINEPREFIX".into(), "${HOME}/p".into()),
                ("ODD KEY".into(), "tab\there\u{1}".into()),
            ],
            launch: LaunchMode::Spawn,
            wineserver: Some("/rt/bin/wineserver".into()),
            log_dir: None,
        }
    }

    #[test]
    fn quote_escapes_what_toml_needs() {
        assert_eq!(quote("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(quote("\u{1}\u{7f}é"), "\"\\u0001\\u007Fé\"");
    }

    #[test]
    fn emitted_v1_reads_back() {
        let e = emit(&spec(), &[1]);
        assert_eq!((e.version, e.skew), (1, None));
        assert_eq!(
            read_emitted(&e.text, &[1]).unwrap(),
            StubAction::Exec(spec())
        );
    }

    #[test]
    fn launch_toml_reads_back_both_kinds() {
        for target in [
            Target::Linked(Linked {
                game_id: "local:0b5c".into(),
                cli: "/d/bin/jmac".into(),
                data_root: Some("/d".into()),
            }),
            Target::Frozen(spec()),
        ] {
            let l = LaunchToml {
                launchspec_version: LAUNCH_TOML_VERSION,
                stub_reads: vec![1],
                target,
            };
            assert_eq!(read_launch_toml(&render_launch_toml(&l)).unwrap(), l);
        }
    }

    #[test]
    fn no_common_version_emits_the_envelope() {
        let e = emit(&spec(), &[7]);
        assert_eq!((e.version, e.skew), (0, Some(Skew::CliTooOld)));
        assert!(matches!(
            read_emitted(&e.text, &[7]).unwrap(),
            StubAction::UpdateWintomac { .. }
        ));
        assert!(render_exec(&spec(), 9).is_err());
    }
}

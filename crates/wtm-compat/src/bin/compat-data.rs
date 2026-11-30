//! `compat-data`: the stdin-to-stdout filter behind `cargo xtask protondb` and
//! `cargo xtask recipes import-protonfixes` (WP-4.3). Built only with the `tool` feature, never
//! in a product build; it opens no file and no socket: xtask verifies the pinned inputs, pipes
//! them in and writes what comes out.
//!
//! ```text
//! compat-data protondb <snapshot> <component> <url> <sha256>   < reports_piiremoved.json
//! compat-data anticheat <snapshot> <component> <url> <sha256>  < games.json
//! compat-data protonfixes                                      < request.json
//! ```
//!
//! `protondb` and `anticheat` print the side-car's text after checking it (exit 1 with the
//! problems on stderr otherwise). `protonfixes` reads `{"commit", "taken", "files": [{"appid",
//! "rel", "text", "aliases", "existing"}]}` and prints one result per file: the recipe text (at
//! the revision a re-import keeps or bumps, linted without the catalog), or why it did not
//! convert.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::process::ExitCode;
use wtm_compat::protonfixes::{self, Input, Outcome};
use wtm_compat::recipe::SourceFile;
use wtm_compat::{Scope, anticheat, lint, protondb};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("protondb") if args.len() == 5 => side_protondb(&args[1..]),
        Some("anticheat") if args.len() == 5 => side_anticheat(&args[1..]),
        Some("protonfixes") if args.len() == 1 => import(),
        _ => Err(
            "usage: compat-data protondb|anticheat <snapshot> <component> <url> <sha256> \
                  | protonfixes"
                .to_owned(),
        ),
    };
    match r {
        Ok(out) => {
            let mut so = std::io::stdout().lock();
            if so
                .write_all(out.as_bytes())
                .and_then(|()| so.flush())
                .is_err()
            {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("compat-data: {e}");
            ExitCode::FAILURE
        }
    }
}

fn side_protondb(a: &[String]) -> Result<String, String> {
    let mut b = protondb::Builder::new();
    protondb::read_dump(std::io::stdin().lock(), &mut b).map_err(|e| e.0)?;
    let s = b.finish(
        &a[0],
        protondb::Source {
            component: a[1].clone(),
            url: a[2].clone(),
            sha256: a[3].clone(),
        },
    );
    let p = s.check();
    if !p.is_empty() {
        return Err(p.join("; "));
    }
    let text = s.to_text();
    match protondb::Sidecar::parse(&text) {
        Ok(back) if back == s => Ok(text),
        Ok(_) => Err("the side-car does not read back the same".into()),
        Err(e) => Err(format!("the side-car does not read back: {e}")),
    }
}

fn side_anticheat(a: &[String]) -> Result<String, String> {
    let mut json = String::new();
    std::io::stdin()
        .read_to_string(&mut json)
        .map_err(|e| format!("stdin: {e}"))?;
    let s = anticheat::build(
        &json,
        &a[0],
        anticheat::Source {
            component: a[1].clone(),
            url: a[2].clone(),
            sha256: a[3].clone(),
        },
    )
    .map_err(|e| e.0)?;
    let text = s.to_text();
    if anticheat::Sidecar::parse(&text).ok().as_ref() != Some(&s) {
        return Err("the side-car does not read back the same".into());
    }
    Ok(text)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    commit: String,
    /// Recipe ids in use outside this import.
    taken: Vec<String>,
    files: Vec<FileIn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIn {
    appid: u32,
    rel: String,
    text: String,
    #[serde(default)]
    aliases: Vec<u32>,
    /// The current `recipes/steam/<appid>.toml` when an earlier import wrote it.
    #[serde(default)]
    existing: Option<String>,
}

#[derive(Serialize)]
struct FileOut {
    appid: u32,
    rel: String,
    /// `recipe`, `todo`, `empty` or `rejected` (lint errors without the catalog).
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    toml: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rev: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    todos: Vec<String>,
}

fn import() -> Result<String, String> {
    let mut json = String::new();
    std::io::stdin()
        .read_to_string(&mut json)
        .map_err(|e| format!("stdin: {e}"))?;
    let req: Request = serde_json::from_str(&json).map_err(|e| format!("request: {e}"))?;
    let mut taken: BTreeSet<String> = req.taken.into_iter().collect();
    let mut out = Vec::new();
    for f in &req.files {
        let input = Input {
            appid: f.appid,
            rel: &f.rel,
            text: &f.text,
            aliases: f.aliases.clone(),
            commit: &req.commit,
        };
        let base = FileOut {
            appid: f.appid,
            rel: f.rel.clone(),
            outcome: "todo",
            id: None,
            toml: None,
            rev: None,
            reason: None,
            todos: vec![],
        };
        out.push(match protonfixes::convert(&input, &taken) {
            Outcome::Recipe(d) => {
                let rev = protonfixes::next_rev(f.existing.as_deref(), &d);
                let text = d.to_toml(rev);
                let rel = format!("steam/{}.toml", f.appid);
                let report = lint(&[SourceFile::bundled(&rel, &text)], None, Scope::Part);
                let errors: Vec<String> = report
                    .problems
                    .iter()
                    .filter(|p| p.is_error())
                    .map(|p| p.message.clone())
                    .collect();
                if errors.is_empty() {
                    taken.insert(d.id.clone());
                    FileOut {
                        outcome: "recipe",
                        id: Some(d.id.clone()),
                        toml: Some(text),
                        rev: Some(rev),
                        todos: d.todos.clone(),
                        ..base
                    }
                } else {
                    FileOut {
                        outcome: "rejected",
                        reason: Some(errors.join("; ")),
                        todos: d.todos.clone(),
                        ..base
                    }
                }
            }
            Outcome::Todo { reason, .. } => FileOut {
                reason: Some(reason),
                ..base
            },
            Outcome::Empty { todos, .. } => FileOut {
                outcome: "empty",
                todos,
                ..base
            },
        });
    }
    let mut s = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
    s.push('\n');
    Ok(s)
}

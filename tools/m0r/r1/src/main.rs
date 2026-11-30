//! `r1`: the WP-0R.1 helper (M0-R risk check R1, DirectShim on Sikarugir's loader).
//!
//! ```text
//! r1 run     --env-file F --out DIR --cwd DIR [--bundle-id ID] [--server-linger S] [--deadline-s N]
//!            [--tail-s N] [--kick] [--screen-locked 0|1] -- PROGRAM ARGS...
//! r1 exec    --env-file F [--cwd DIR] [--deadline-s N] [--log FILE] -- PROGRAM ARGS...
//! r1 gamelog --log FILE --pid N
//! r1 summary --runs DIR --bundle-id ID --name NAME [--out FILE]
//! ```
//! Driven by `tools/m0r/r1/run.sh`, which holds the wine/gui locks and does the sweep.

mod envfile;
mod gamelog;
mod kv;
mod lsapp;
mod proc;
mod spawn;
mod summary;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

struct Args {
    flags: HashMap<String, String>,
    bools: Vec<String>,
    rest: Vec<String>,
}

fn parse_args(argv: &[String], bool_flags: &[&str]) -> Result<Args, String> {
    let mut a = Args {
        flags: HashMap::new(),
        bools: Vec::new(),
        rest: Vec::new(),
    };
    let mut i = 0;
    while i < argv.len() {
        let s = &argv[i];
        if s == "--" {
            a.rest = argv[i + 1..].to_vec();
            break;
        }
        let Some(name) = s.strip_prefix("--") else {
            return Err(format!("unexpected argument {s:?}"));
        };
        if bool_flags.contains(&name) {
            a.bools.push(name.to_string());
            i += 1;
            continue;
        }
        let v = argv
            .get(i + 1)
            .ok_or_else(|| format!("--{name} needs a value"))?;
        a.flags.insert(name.to_string(), v.clone());
        i += 2;
    }
    Ok(a)
}

impl Args {
    fn req(&self, k: &str) -> Result<&str, String> {
        self.flags
            .get(k)
            .map(String::as_str)
            .ok_or_else(|| format!("missing --{k}"))
    }
    fn opt(&self, k: &str) -> Option<&str> {
        self.flags.get(k).map(String::as_str)
    }
    fn num(&self, k: &str, default: u64) -> Result<u64, String> {
        match self.opt(k) {
            None => Ok(default),
            Some(v) => v.parse().map_err(|_| format!("--{k}: not a number: {v}")),
        }
    }
    fn has(&self, k: &str) -> bool {
        self.bools.iter().any(|b| b == k)
    }
    fn program(&self) -> Result<(PathBuf, Vec<String>), String> {
        let (p, a) = self.rest.split_first().ok_or("missing -- PROGRAM ARGS")?;
        Ok((PathBuf::from(p), a.to_vec()))
    }
}

fn cmd_run(a: &Args) -> Result<(), String> {
    let (program, args) = a.program()?;
    let o = spawn::RunOpts {
        env_file: a.req("env-file")?.into(),
        out: a.req("out")?.into(),
        cwd: a.req("cwd")?.into(),
        bundle_id: a.opt("bundle-id").map(str::to_string),
        server_linger: a.opt("server-linger").map(|v| v.parse().unwrap_or(3)),
        deadline: Duration::from_secs(a.num("deadline-s", 60)?),
        tail: Duration::from_secs(a.num("tail-s", 10)?),
        kick: a.has("kick"),
        screen_locked: a.opt("screen-locked") == Some("1"),
        program,
        args,
    };
    let kv = spawn::run(&o)?;
    print!("{}", kv.render());
    Ok(())
}

fn cmd_exec(a: &Args) -> Result<i32, String> {
    let (program, args) = a.program()?;
    let cwd = PathBuf::from(a.opt("cwd").unwrap_or("/"));
    let (rc, elapsed) = spawn::exec(
        Path::new(a.req("env-file")?),
        &cwd,
        Duration::from_secs(a.num("deadline-s", 60)?),
        a.opt("log").map(Path::new),
        &program,
        &args,
    )?;
    eprintln!(
        "r1 exec: rc={rc} elapsed_ms={elapsed} program={}",
        program.display()
    );
    Ok(rc)
}

fn cmd_gamelog(a: &Args) -> Result<(), String> {
    let log = a.req("log")?;
    let pid: u32 = a.req("pid")?.parse().map_err(|_| "--pid: not a number")?;
    let text = std::fs::read_to_string(log).map_err(|e| format!("{log}: {e}"))?;
    let r = gamelog::report(&gamelog::parse(&text), pid);
    print!("{}", r.to_kv().render());
    Ok(())
}

fn cmd_summary(a: &Args) -> Result<(), String> {
    let runs = summary::load(Path::new(a.req("runs")?))?;
    let x = summary::Expect {
        bundle_id: a.req("bundle-id")?,
        name: a.req("name")?,
    };
    let kv = summary::summarize(&runs, &x);
    if let Some(out) = a.opt("out") {
        std::fs::write(out, kv.render()).map_err(|e| format!("{out}: {e}"))?;
    }
    if let Some(t) = a.opt("table") {
        std::fs::write(t, summary::table(&runs, &x)).map_err(|e| format!("{t}: {e}"))?;
    }
    print!("{}", summary::text(&kv));
    Ok(())
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some((sub, rest)) = argv.split_first() else {
        eprintln!("usage: r1 run|exec|gamelog|summary … (see src/main.rs)");
        return ExitCode::from(2);
    };
    let parsed = parse_args(rest, &["kick"]);
    let res = parsed.and_then(|a| match sub.as_str() {
        "run" => cmd_run(&a).map(|_| 0),
        "exec" => cmd_exec(&a),
        "gamelog" => cmd_gamelog(&a).map(|_| 0),
        "summary" => cmd_summary(&a).map(|_| 0),
        other => Err(format!("unknown subcommand {other}")),
    });
    match res {
        Ok(rc) => ExitCode::from(rc.clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("r1 {sub}: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_flags_bools_and_program() {
        let a = parse_args(
            &v(&[
                "--env-file",
                "e",
                "--kick",
                "--deadline-s",
                "9",
                "--",
                "/p",
                "x.exe",
                "--frames",
                "3",
            ]),
            &["kick"],
        )
        .unwrap();
        assert_eq!(a.req("env-file").unwrap(), "e");
        assert!(a.has("kick"));
        assert_eq!(a.num("deadline-s", 60).unwrap(), 9);
        assert_eq!(a.num("tail-s", 10).unwrap(), 10);
        let (p, args) = a.program().unwrap();
        assert_eq!(p, PathBuf::from("/p"));
        assert_eq!(args, v(&["x.exe", "--frames", "3"]));
    }

    #[test]
    fn rejects_bad_args() {
        assert!(parse_args(&v(&["stray"]), &[]).is_err());
        assert!(parse_args(&v(&["--out"]), &[]).is_err());
        let a = parse_args(&v(&["--deadline-s", "x"]), &[]).unwrap();
        assert!(a.num("deadline-s", 1).is_err());
        assert!(a.req("out").is_err());
        assert!(a.program().is_err());
    }
}
